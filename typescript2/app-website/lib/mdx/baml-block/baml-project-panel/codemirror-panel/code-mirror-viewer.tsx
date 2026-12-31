'use client';
import { BAML } from '@boundaryml/baml-lezer';
import { autocompletion } from '@codemirror/autocomplete';
import { javascript } from '@codemirror/lang-javascript';
import { linter } from '@codemirror/lint';
import {
  createDefaultMapFromCDN,
  createSystem,
  createVirtualTypeScriptEnvironment,
} from '@typescript/vfs';
import { hyperLink } from '@uiw/codemirror-extensions-hyper-link';
import { langs } from '@uiw/codemirror-extensions-langs';
import { vscodeLightInit } from '@uiw/codemirror-theme-vscode';
import CodeMirror, {
  Compartment,
  EditorView,
  type Extension,
  type ReactCodeMirrorRef,
} from '@uiw/react-codemirror';
import {
  tsAutocomplete,
  tsFacet,
  tsHover,
  tsLinter,
  tsSync,
} from '@valtown/codemirror-ts';
import { inlineCopilot } from 'codemirror-copilot';
import { useStore } from 'jotai';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import ts from 'typescript';
import { CodeMirrorDiagnosticsAtom } from '../atoms';
import type { ICodeBlock } from '../types';

const extensionMap = {
  baml: [BAML()],
  js: [langs.javascript()],
  json: [langs.json()],
  jsx: [langs.jsx()],
  py: [langs.python()],
  python: [langs.python()],
};

export interface GeneratedFile {
  path: string;
  content: string;
}

export const CodeMirrorViewer = ({
  lang,
  fileContent,
  generatedFiles,
  shouldScrollDown,
  isReadOnly,
  onContentChange,
  onAutocompleteTrigger,
}: {
  lang: ICodeBlock['language'];
  fileContent: ICodeBlock;
  generatedFiles?: GeneratedFile[];
  shouldScrollDown: boolean;
  isReadOnly?: boolean;
  onContentChange: (content: string) => void;
  onAutocompleteTrigger?: (content: string) => Promise<string>;
}) => {
  const ref = useRef<ReactCodeMirrorRef>({});
  const store = useStore();

  const makeLinter = useCallback(() => {
    if (lang === 'baml') {
      return linter(
        () => {
          try {
            const diags = store.get(CodeMirrorDiagnosticsAtom);
            return diags.map((d) => {
              return {
                from: d.from,
                message: d.message,
                severity: d.severity,
                to: d.to - 1,
              };
            });
          } catch (e) {
            console.error('Error getting diagnostics', e);
            return [];
          }
        },
        { delay: 200 },
      );
    }
    if (lang === 'python') {
    }
    return [];
  }, [store, lang]);

  const compartment = useMemo(() => new Compartment(), []);

  const [extensions, setExtensions] = useState<Extension[]>([]);

  useEffect(() => {
    if (ref.current?.view?.contentDOM) {
      const line = ref.current.view.state.doc.lineAt(
        ref.current.view.state.doc.length,
      );
      if (line && shouldScrollDown) {
        ref.current.view?.dispatch({
          scrollIntoView: true,
          selection: { anchor: line.from, head: undefined },
        });
      }
    }
  }, [fileContent, ref, shouldScrollDown]);

  useEffect(() => {
    async function initializeExtensions() {
      try {
        if (lang === 'typescript') {
          console.log('initializing ts extensions');
          const fsMap = await createDefaultMapFromCDN(
            { target: ts.ScriptTarget.ES2022 },
            '5.6.3',
            true,
            ts,
          );
          const system = createSystem(fsMap);
          const compilerOpts = {
            lib: ['es2022', 'dom'],
          };
          const baml_dir = '/baml_client';
          let generated_files_paths: string[] = [];
          if (generatedFiles) {
            generated_files_paths = generatedFiles.map(
              (f) => baml_dir + '/' + f.path,
            );
            generatedFiles.forEach((f) => {
              fsMap.set(baml_dir + '/' + f.path, f.content);
            });
          }
          const env = createVirtualTypeScriptEnvironment(
            system,
            generated_files_paths,
            ts,
            compilerOpts,
          );
          for (const f of generatedFiles ?? []) {
            env.createFile(baml_dir + '/' + f.path, f.content);
          }

          const tsExtensions = [
            langs.typescript(),
            javascript({ typescript: true }),
            tsFacet.of({ env, path: 'index.ts' }),
            tsSync(),
            tsLinter(),
            tsHover(),
            autocompletion({
              override: [tsAutocomplete()],
            }),
          ];

          setExtensions([...tsExtensions, EditorView.lineWrapping, hyperLink]);
          return;
        }

        setExtensions([
          ...(extensionMap[lang as keyof typeof extensionMap] || []),
          EditorView.lineWrapping,
          lang === 'baml' ? compartment.of(makeLinter()) : [],
          hyperLink,
        ]);
      } catch (e) {
        console.error('Error initializing extensions', e);
        setExtensions([]);
      }
    }

    void initializeExtensions();
  }, [
    JSON.stringify(generatedFiles?.map((f) => f.content)),
    compartment,
    lang,
    makeLinter,
  ]);

  const inlineCopilotExtension = useMemo(
    () => [
      inlineCopilot(async (prefix: string, suffix: string) => {
        if (isReadOnly) {
          return '';
        }
        const res = await fetch('/api/completion', {
          body: JSON.stringify({ language: lang, prefix, suffix }),
          method: 'POST',
        });
        const { prediction } = await res.json();
        return prediction;
      }, 500),
    ],
    [lang, isReadOnly],
  );

  const theme = vscodeLightInit({
    settings: {
      fontSize: '11px',
      gutterActiveForeground: '#808080',
      gutterBackground: '#fff',
      gutterBorder: '#fff',
      gutterForeground: '#808080',
      // this must be a transparent color or selection will be invisible
      lineHighlight: '#c7c7c76e',
    },
  });

  useEffect(() => {
    onContentChange?.(fileContent.code);
  }, [fileContent.code]);

  useEffect(() => {
    if (lang !== 'baml') {
      return;
    }
    if (ref.current?.view) {
      const view = ref.current.view;
      view.dispatch({
        effects: compartment.reconfigure([makeLinter()]),
      });
    }
  }, [fileContent.code, lang, makeLinter, compartment]);

  const handleReset = () => {};

  const handleSave = () => {
    console.log('Saving changes...');
  };

  return (
    <div className="h-fit w-full">
      <div
        className="h-full w-full"
        onKeyDown={(e) => {
          if ((e.metaKey || e.ctrlKey) && e.key === 's') {
            e.preventDefault();
          }
        }}
      >
        <CodeMirror
          className="border-none text-xs"
          extensions={[...extensions, ...inlineCopilotExtension]}
          height="100%"
          id={lang}
          key={lang}
          onChange={(value) => {
            onContentChange?.(value);
          }}
          readOnly={false}
          ref={ref}
          style={{ height: '100%', width: '100%' }}
          theme={theme}
          value={fileContent.code}
          width="100%"
        />
      </div>
    </div>
  );
};

CodeMirrorViewer.displayName = 'CodeMirrorViewer';
