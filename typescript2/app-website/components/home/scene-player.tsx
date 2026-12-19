'use client';

import { Pause, Play, RotateCcw } from 'lucide-react';
import { type ComponentType, useEffect, useRef, useState } from 'react';
import { useReducedMotion, useVisible } from '@/components/home/pinned';

export type SceneDef = {
  steps: number;
  title: string;
  View: ComponentType<{ step: number }>;
};

const STEP_MS = 1300;
const HOLD_MS = STEP_MS * 2;

export function ScenePlayer({ scenes: SCENES }: { scenes: SceneDef[] }) {
  const ref = useRef<HTMLDivElement>(null);
  const visible = useVisible(ref);
  const reduce = useReducedMotion();
  const [scene, setScene] = useState(0);
  const [step, setStep] = useState(0);
  const [playing, setPlaying] = useState(true);
  const [auto, setAuto] = useState(true);
  const current = SCENES[scene] ?? SCENES[0];
  const last = current.steps;
  const done = step >= last;
  const single = SCENES.length === 1;

  useEffect(() => {
    if (reduce) {
      setStep(last);
      return;
    }
    if (!visible || !playing) return;
    if (done) {
      if (!auto || single) return;
      const hold = setTimeout(() => {
        setScene((n) => (n + 1) % SCENES.length);
        setStep(0);
      }, HOLD_MS);
      return () => clearTimeout(hold);
    }
    const timer = setTimeout(
      () => setStep((n) => n + 1),
      step === 0 ? 600 : STEP_MS,
    );
    return () => clearTimeout(timer);
  }, [step, last, visible, reduce, playing, done, auto, single, SCENES.length]);

  const go = (i: number) => {
    setAuto(false);
    setScene(i);
    setStep(reduce ? SCENES[i].steps : 0);
    setPlaying(true);
  };
  const nextIndex = (scene + 1) % SCENES.length;
  const next = SCENES[nextIndex];

  const View = current.View;
  return (
    <div
      className="overflow-hidden rounded-lg border border-rule bg-raised"
      ref={ref}
    >
      <div
        className={`flex gap-1 border-b border-rule px-2 pt-2 ${single ? 'hidden' : ''}`}
      >
        {SCENES.map((sc, i) => (
          <button
            className={`relative cursor-pointer whitespace-nowrap px-3 pt-1.5 pb-2.5 text-[13px] transition-colors ${i === scene ? 'text-head' : 'text-muted hover:text-ink'}`}
            key={sc.title}
            onClick={() => go(i)}
            type="button"
          >
            {sc.title}
            <span
              className="absolute inset-x-3 bottom-0 h-0.5 rounded-full bg-clover transition-opacity"
              style={{ opacity: i === scene ? 1 : 0 }}
            />
          </button>
        ))}
      </div>
      {/* biome-ignore lint/a11y/useKeyWithClickEvents: the controls below do the same from the keyboard */}
      <div
        className="cursor-pointer"
        onClick={() => {
          setAuto(false);
          if (done) setStep(0);
          setPlaying((p) => (done ? true : !p));
        }}
      >
        <View step={step} />
      </div>
      <div className="flex items-center gap-3 border-t border-rule px-4 py-2.5 text-[12.5px]">
        <button
          aria-label={done ? 'Replay' : playing ? 'Pause' : 'Play'}
          className="focus-ring grid size-7 cursor-pointer place-items-center rounded-full bg-white/[0.06] text-ink hover:bg-white/10"
          onClick={() => {
            setAuto(false);
            if (done) setStep(0);
            setPlaying((p) => (done ? true : !p));
          }}
          type="button"
        >
          {done ? (
            <RotateCcw className="size-3.5" />
          ) : playing ? (
            <Pause className="size-3.5" />
          ) : (
            <Play className="size-3.5" />
          )}
        </button>
        <div className="flex flex-1 items-center gap-1.5">
          {Array.from({ length: last }, (_, i) => (
            <button
              aria-label={`Step ${i + 1}`}
              className="h-1.5 flex-1 cursor-pointer rounded-full transition-colors"
              // biome-ignore lint/suspicious/noArrayIndexKey: steps
              key={i}
              onClick={() => {
                setAuto(false);
                setStep(i + 1);
                setPlaying(false);
              }}
              style={{
                background:
                  i < step ? 'var(--color-clover)' : 'rgba(255,255,255,0.1)',
              }}
              type="button"
            />
          ))}
          {auto && !single && (
            <span className="relative h-1.5 flex-[2] overflow-hidden rounded-full bg-white/10">
              {done && playing && visible && (
                <span
                  className="meter-next absolute inset-y-0 left-0 rounded-full bg-white/40"
                  key={scene}
                  style={{ animationDuration: `${HOLD_MS}ms` }}
                />
              )}
              <style>
                {
                  '.meter-next{width:0;animation-name:meter-next;animation-timing-function:linear;animation-fill-mode:forwards}@keyframes meter-next{to{width:100%}}'
                }
              </style>
            </span>
          )}
        </div>
        <button
          aria-hidden={!done}
          className={`cursor-pointer whitespace-nowrap text-ink-2 transition-[opacity,color] duration-300 hover:text-head ${done ? '' : 'invisible opacity-0'} ${single ? 'hidden' : ''}`}
          onClick={() => go(nextIndex)}
          tabIndex={done ? 0 : -1}
          type="button"
        >
          Next: {next.title} →
        </button>
      </div>
    </div>
  );
}
