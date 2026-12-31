import type { WasmChatMessagePartMedia } from '@gloo-ai/baml-schema-wasm-web';
/* eslint-disable @typescript-eslint/require-await */
import { useAtomValue } from 'jotai';
import { ExternalLinkIcon, ImageIcon, Music } from 'lucide-react';
import Link from 'next/link';
import { useState } from 'react';
import useSWR from 'swr';
import { wasmAtom } from '../../atoms';
import { isDebugModeAtom } from './render-text';

interface WebviewMediaProps {
  bamlMediaType: 'image' | 'audio';
  media: WasmChatMessagePartMedia;
}

export const WebviewMedia: React.FC<WebviewMediaProps> = ({
  bamlMediaType,
  media,
}) => {
  const wasm = useAtomValue(wasmAtom);
  const isDebugMode = useAtomValue(isDebugModeAtom);
  const [imageStats, setImageStats] = useState<{
    width: number;
    height: number;
    size: string;
  }>();

  const {
    data: mediaUrl,
    error,
    isLoading,
  } = useSWR(
    { content: media.content, swr: 'WebviewMedia', type: media.type },
    async () => {
      if (!wasm) {
        throw new Error('wasm not loaded');
      }

      switch (media.type) {
        case wasm.WasmChatMessagePartMediaType.File:
          return `${media.content}`;
        case wasm.WasmChatMessagePartMediaType.Url:
          return media.content;
        case wasm.WasmChatMessagePartMediaType.Error:
          throw new Error(media.content);
        default:
          throw new Error('unknown media type');
      }
    },
  );

  if (error) {
    return (
      <div className="rounded-lg bg-destructive/15 px-4 py-3 text-destructive">
        <p className="text-sm font-medium">Error loading {bamlMediaType}</p>
        <p className="mt-1 text-xs">{error.message}</p>
      </div>
    );
  }

  if (isLoading) {
    return (
      <div className="flex h-[100px] items-center justify-center rounded-lg bg-muted">
        <p className="text-sm text-muted-foreground">
          Loading {bamlMediaType}...
        </p>
      </div>
    );
  }

  const onImageLoad = (e: React.SyntheticEvent<HTMLImageElement>) => {
    const img = e.currentTarget;
    const { naturalWidth, naturalHeight } = img;
    let size = 'Unknown';
    if (mediaUrl?.startsWith('data:')) {
      const base64Length = mediaUrl.split(',')[1]?.length;
      const sizeInBytes = base64Length ? base64Length * 0.75 : 0;
      size =
        sizeInBytes > 1048576
          ? `${(sizeInBytes / 1048576).toFixed(2)} MB`
          : `${(sizeInBytes / 1024).toFixed(2)} KB`;
    } else {
      const sizeInBytes = naturalWidth * naturalHeight * 4;
      size =
        sizeInBytes > 1048576
          ? `${(sizeInBytes / 1048576).toFixed(2)} MB`
          : `${(sizeInBytes / 1024).toFixed(2)} KB`;
    }
    setImageStats({ height: naturalHeight, size, width: naturalWidth });
  };

  return (
    <div className="w-full">
      {isDebugMode && bamlMediaType === 'image' && (
        <div className="flex flex-row items-center justify-start gap-4 border-b border-border bg-muted px-3 py-2 text-xs text-muted-foreground">
          <div className="flex items-center gap-1.5">
            <span className="text-muted-foreground/60">Dimensions:</span>
            <span className="font-medium">
              {imageStats?.width ?? '?'}×{imageStats?.height ?? '?'}
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <span className="text-muted-foreground/60">Size:</span>
            <span className="font-medium">{imageStats?.size ?? '?'}</span>
          </div>
          <div className="flex items-center gap-1.5">
            <span className="text-muted-foreground/60">Tokens (est.):</span>
            <span className="font-medium">
              {Math.ceil(
                ((imageStats?.width ?? 0) * (imageStats?.height ?? 0)) / 750,
              )}
            </span>
          </div>
        </div>
      )}
      <div className="relative w-fit">
        <div className="flex w-full items-center gap-2 rounded-t-lg bg-black/50 px-2 py-1 text-xs text-white">
          {bamlMediaType === 'image' ? (
            <ImageIcon className="h-3 w-3" />
          ) : (
            <Music className="h-3 w-3" />
          )}
          {mediaUrl && (
            <Link
              className="flex items-center gap-1 transition-colors hover:text-blue-300"
              href={mediaUrl}
              rel="noopener noreferrer"
              target="_blank"
            >
              <ExternalLinkIcon className="h-3 w-3" />
              <span className="max-w-[150px] truncate">{mediaUrl}</span>
            </Link>
          )}
        </div>
        {bamlMediaType === 'image' ? (
          // eslint-disable-next-line @next/next/no-img-element
          <img
            alt={'Media Not Found'}
            className="mx-auto max-h-[300px] max-w-[300px] rounded-b-lg object-contain"
            onLoad={onImageLoad}
            src={mediaUrl}
          />
        ) : (
          <audio className="w-full p-2" controls>
            <source src={mediaUrl} />
            <track kind="captions" />
            Your browser does not support the audio element.
          </audio>
        )}
      </div>
    </div>
  );
};
