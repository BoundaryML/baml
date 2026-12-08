// Codex CLI internals: how one turn's prompt reaches the process.

/// (internal) One CLI run's prompt: the text the CLI reads on stdin, and the
/// image files it attaches with --image.
class PromptInput {
    text: string,
    images: string[],
}

/// (internal) The turn's input as stdin text plus attachments: text reads
/// as given, and each image becomes `[image N]` and is written to `dir` as
/// the Nth attachment. The CLI takes images only as files passed apart from
/// the prompt, so the numbered placeholder is what ties each one to its place
/// in the text.
function prompt_input(parts: ai.internal.HarnessPart[], dir: string) -> PromptInput {
    let text = "";
    let images: string[] = [];
    for (let part in parts) {
        match (part) {
            let t: string => {
                text = text + t;
                null
            },
            let media: ai.MediaPart => {
                images.push(_write_image(media, dir, images.length() + 1));
                text = `${text}[image ${images.length()}]`;
                null
            },
        };
    }
    PromptInput {
        text: text,
        images: images,
    }
}

/// (internal) One image part written to `dir` as attachment `n`. A URL is
/// fetched first, since the CLI reads files only. The CLI has no PDF, audio
/// or video input, so those are a typed error, never a silent placeholder.
function _write_image(media: ai.MediaPart, dir: string, n: int) -> string {
    let modality = ai.internal.modality(media);
    if (modality != "image") {
        let kind = if (modality == "") {
            media.effective_mime_type()
        } else {
            modality
        };
        throw _reject(`codex does not support ${kind} prompt input`);
    }
    let resolved = ai.wire.resolve_media(media, true);
    let mime = resolved.mime_type.to_lower_case();
    let extension: string = _image_extension(mime) else {
        throw _reject(
            `codex does not accept ${resolved.mime_type} images: it supports image/jpeg, image/png, image/gif and image/webp`,
        );
    };
    let path = baml.path.join([dir, `image-${n}.${extension}`]);
    baml.fs.write_bytes(path, uint8array.from_base64(resolved.base64 ?? ""));
    path
}

/// (internal) The file extension for the four image media types OpenAI's
/// models accept, or null for any other.
function _image_extension(mime: string) -> string? {
    match (mime) {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => null,
    }
}

function _reject(detail: string) -> ai.errors.InvalidRequest {
    ai.errors.InvalidRequest {
        provider: "codex",
        status_code: null,
        detail: detail,
        raw_body: null,
    }
}
