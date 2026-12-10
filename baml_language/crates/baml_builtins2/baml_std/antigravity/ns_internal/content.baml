/// (internal) One newline-terminated stream-json user message built from
/// `ai.internal.harness_parts(prompt, suffix)`. `agy` stream-json stdin
/// currently accepts text blocks only, so any media part — whether from the
/// prompt or from journal entries — raises a typed `InvalidRequest`.
function stdin_message(parts: ai.internal.HarnessPart[]) -> string {
    let text = "";
    for (let part in parts) {
        match (part) {
            let t: string => {
                text = text + t;
                null
            },
            let media: ai.MediaPart => {
                let modality = ai.internal.modality(media);
                let kind = if (modality != "") {
                    modality
                } else if (media.effective_mime_type() != "") {
                    media.effective_mime_type()
                } else {
                    "media"
                };
                throw ai.errors.InvalidRequest {
                    provider: "antigravity",
                    status_code: null,
                    detail: `antigravity does not support ${kind} prompt input`,
                    raw_body: null,
                };
            },
        };
    }
    let message: json = {
        "event": "user",
        "message": {
            "role": "user",
            "content": [{ "type": "text", "text": text }],
        },
    };
    `${baml.json.stringify(message)}\n`
}
