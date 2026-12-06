/// (internal) One newline-terminated stream-json user message. The prompt
/// keeps its role headers and message breaks; cache delimiters drop. The
/// suffix carries the folded journal and, when needed, the tool protocol.
function stdin_message(prompt: ai.Prompt, suffix: string) -> string {
    let messages: string[] = [];
    for (let m in prompt.messages()) {
        let text = if (m.role == "") { "" } else { `[${m.role}]\n` };
        for (let part in m.parts) {
            match (part) {
                let t: string => {
                    text = text + t;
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
                let delimiter: ai.CacheDelimiter => null,
            };
        }
        messages.push(text);
    }
    let message: json = {
        "event": "user",
        "message": {
            "role": "user",
            "content": [{ "type": "text", "text": messages.join("\n\n") + suffix }],
        },
    };
    `${baml.json.stringify(message)}\n`
}
