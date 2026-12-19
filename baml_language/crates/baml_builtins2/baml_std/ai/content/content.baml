class Text {
    text: string,
}

class Reasoning {
    summary: string,
}

class ToolUse {
    id: string,
    name: string,
    args: map<string, unknown>,
}

class Media {
    media: root.MediaPart,
    provider_id: string?,
    revised_prompt: string?,

    function kind(self) -> string {
        root.internal.modality(self.media)
    }

    function new(
        value: image | audio | video | pdf,
        provider_id: string? = null,
        revised_prompt: string? = null,
    ) -> Media {
        Media {
            media: value,
            provider_id: provider_id,
            revised_prompt: revised_prompt,
        }
    }
}

type Block = Text | Media;

type ModelBlock = Block | Reasoning | ToolUse;

function blocks(items: (string | image | audio | video | pdf | Text | Media)[]) -> Block[] {
    let out: Block[] = [];
    for (let item in items) {
        match (item) {
            let text: string => {
                out.push(Text { text: text });
                null
            },
            let block: Block => {
                out.push(block);
                null
            },
            let media: image | audio | video | pdf => {
                out.push(Media.new(media));
                null
            },
        };
    }
    out
}

function text(content: Block[]) -> string {
    let out = "";
    for (let block in content) {
        match (block) {
            let t: Text => {
                out = `${out}${t.text}`;
                null
            },
            let m: Media => {
                out = `${out}[${m.kind()}]`;
                null
            },
        };
    }
    out
}

enum StopReason {
    Complete,
    ToolUse,
    MaxTokens,
    Refused,
    Failed,
}
