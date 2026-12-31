'use client';
import { atom, createStore, useAtom, useAtomValue } from 'jotai';
import { useCallback, useEffect, useMemo } from 'react';
import { ErrorBoundary } from 'react-error-boundary';
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from '@/components/ui/resizable';
import { ScrollArea } from '@/components/ui/scroll-area';

import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import {
  filesAtom,
  generatedFilesByLangAtom,
  sandboxFilesAtom,
} from './baml-project-panel/atoms';
import SandboxPanel from './baml-project-panel/code-sandbox/sandbox-panel';
import { CodeMirrorViewer } from './baml-project-panel/codemirror-panel/code-mirror-viewer';
import JotaiProvider from './baml-project-panel/jotai';
import PromptPreview from './baml-project-panel/playground-panel/prompt-preview';
import type { ICodeBlock } from './baml-project-panel/types';

const fakePythonCode = `
def hello_world():
    print("Hello, world!")
`;

const blockIdAtom = atom<string>('');

const fakeBamlCode = `
class Hi {
  prop string @description("This is a stringggg")
}

`;

const fakePythonCodeBlock: ICodeBlock = {
  code: fakePythonCode,
  id: 'main.py',
  language: 'python',
};

const fakeTypescriptCode = `
import { b } from "./baml_client";
let hasAnError: string = 10;

function increment(num: number) {
  return num + 1;
}

interface Hello {
  name: string;
}

const hello: Hello = {
  name: "Aaron",
};

console.log(hello.name);

increment('not a number');
console.log("Hello, world! from TS");

`;
const fakeTypescriptCodeBlock: ICodeBlock = {
  code: fakeTypescriptCode,
  id: 'main.ts',
  language: 'typescript',
};

export default function BamlBlock({
  name,
  bamlCode,
  languageCode,
  language,
}: {
  name: string;
  bamlCode: string;
  languageCode: string;
  language: 'python' | 'typescript';
}) {
  const store = useMemo(() => {
    const uniqueStore = createStore();
    uniqueStore.set(blockIdAtom, name);
    return uniqueStore;
  }, [name]);

  return (
    <div className="not-prose h-fit w-full pb-8">
      <ErrorBoundary fallback={<div>Error rendering playground</div>}>
        <JotaiProvider store={store}>
          <BamlContainer
            bamlCode={bamlCode}
            id={name}
            language={language}
            languageCode={languageCode}
          />
        </JotaiProvider>
      </ErrorBoundary>
    </div>
  );
}

const BamlContainer = ({
  bamlCode,
  id,
  languageCode,
  language,
}: // status,
{
  bamlCode: string;
  id: string;
  languageCode: string | undefined;
  language: 'python' | 'typescript';
  // status: "loading" | "success" | "error";
}) => {
  const [file, setFile] = useAtom(filesAtom);
  const [sandboxFile, setSandboxFile] = useAtom(sandboxFilesAtom);
  const generated = useAtomValue(generatedFilesByLangAtom(language));

  const handleContentChange = useCallback(
    (content: string) => {
      setFile(content);
    },
    [setFile],
  );

  useEffect(() => {
    setFile(bamlCode);
  }, [bamlCode, setFile]);

  useEffect(() => {
    setSandboxFile(languageCode || '');
  }, [languageCode, setSandboxFile]);

  return (
    <>
      <Tabs className="h-[600px] w-full" defaultValue="baml">
        <TabsList className="flex border-b">
          <TabsTrigger className="flex-1" value="baml">
            Prompt with BAML{' '}
            {/* {status === "loading" && (
              <Loader2 className="ml-2 inline h-4 w-4 animate-spin" />
            )} */}
          </TabsTrigger>
          {language !== undefined && (
            <TabsTrigger className="flex-1" value="run">
              Run it in {language}{' '}
              {/* {status === "loading" && (
              <Loader2 className="ml-2 inline h-4 w-4 animate-spin" />
            )} */}
            </TabsTrigger>
          )}
        </TabsList>
        <TabsContent className="h-[calc(100%-70px)] w-full" value="baml">
          <ResizablePanelGroup
            className="h-full overflow-y-clip"
            direction="horizontal"
          >
            <ResizablePanel className="h-full" defaultSize={40}>
              <ScrollArea className="relative h-full flex-1" type="always">
                <ErrorBoundary fallback={<div>Error</div>}>
                  <CodeMirrorViewer
                    fileContent={{
                      code: file,
                      id,
                      language: 'baml',
                    }}
                    generatedFiles={[]}
                    isReadOnly={false}
                    lang="baml"
                    onContentChange={handleContentChange}
                    shouldScrollDown={false}
                  />
                  {/* {status === "loading" && (
                    <div className="absolute right-4 top-4 flex items-center justify-center text-gray-500">
                      <Loader2 className="h-4 w-4 animate-spin" />
                    </div>
                  )} */}
                </ErrorBoundary>
              </ScrollArea>
            </ResizablePanel>
            <ResizableHandle className="border-none !bg-inherit" withHandle />
            <ResizablePanel
              className="h-full border-[1px] border-gray-200"
              defaultSize={60}
            >
              <PromptPreview />
            </ResizablePanel>
          </ResizablePanelGroup>
        </TabsContent>
        <TabsContent className="h-full w-full " value="run">
          <div className="flex h-full flex-col">
            <SandboxPanel
              codeBlock={{
                code: sandboxFile,
                id: `${id}-sandbox`,
                language: language,
              }}
              generated={generated ?? []}
              isCodeblockLoading={false}
            />
          </div>
        </TabsContent>
      </Tabs>
    </>
  );
};
