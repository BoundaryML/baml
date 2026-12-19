import { BamlAudio, BamlImage, BamlPdf, BamlVideo } from './native.js';
import { invokeTarget } from './proto.js';

declare module './native.js' {
    namespace BamlImage {
        function fromFile(file: string, mimeType?: string | null): BamlImage;
    }
    namespace BamlAudio {
        function fromFile(file: string, mimeType?: string | null): BamlAudio;
    }
    namespace BamlVideo {
        function fromFile(file: string, mimeType?: string | null): BamlVideo;
    }
    namespace BamlPdf {
        function fromFile(file: string, mimeType?: string | null): BamlPdf;
    }
}

function fromFile<Media>(classFqn: string): (file: string, mimeType?: string | null) => Media {
    return (file, mimeType) =>
        invokeTarget(`${classFqn}.from_file`, { file, mime_type: mimeType ?? null }, undefined, false) as Media;
}

BamlImage.fromFile = fromFile<BamlImage>('baml.media.Image');
BamlAudio.fromFile = fromFile<BamlAudio>('baml.media.Audio');
BamlVideo.fromFile = fromFile<BamlVideo>('baml.media.Video');
BamlPdf.fromFile = fromFile<BamlPdf>('baml.media.Pdf');
