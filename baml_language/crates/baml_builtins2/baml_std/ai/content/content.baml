/// A model turn is structured blocks, never a bare string and never an HTTP
/// envelope.
class Text {
    text: string,
    implements baml.Clone {}
}

class Reasoning {
    summary: string,
    implements baml.Clone {}
}

class ToolUse {
    id: string,
    name: string,
    args: map<string, unknown>,

    implements baml.Clone {
        function clone(self) -> Self throws never {
            own cloned: map<string, unknown> = baml.internal.clone_unknown_map(self.args);
            ToolUse {
                id: self.id,
                name: self.name,
                args: own cloned,
            }
        }
    }
}

/// A media payload: a screenshot a runner attaches to a user turn, a file a
/// tool returned, a generated image a model produced. The value is a real BAML
/// media value, so `-> image` returns something callers can save or pass
/// straight back into another prompt.
///
/// `provider_id` and `revised_prompt` are provenance of GENERATED output and
/// are null on input.
class Media {
    media: root.MediaPart,
    provider_id: string?,
    revised_prompt: string?,

    implements baml.Clone {}

    /// The payload's media kind by its MIME type: "image", "audio", "video",
    /// or "pdf" ("" for a MIME type that names none of them).
    function kind(self) -> string {
        root.internal.modality(self.media)
    }

    /// Wrap a media value a client just built from a provider payload.
    function new(
        own value: image | audio | video | pdf,
        provider_id: string? = null,
        revised_prompt: string? = null,
    ) -> Media {
        Media {
            media: own value,
            provider_id: provider_id,
            revised_prompt: revised_prompt,
        }
    }
}

/// What any turn may carry.
type Block = Text | Media;

/// What a model turn produces: any `Block` plus the model-only reasoning and
/// tool-use blocks. Every other turn carries `Block[]`.
type ModelBlock = Block | Reasoning | ToolUse;

/// Content blocks from ordinary values: a bare `string` becomes `Text`, a bare
/// `image` / `audio` / `video` / `pdf` becomes `Media` with null provenance, and
/// a block already built passes through. The one constructor behind
/// `ai.events.UserMessage.of` and `ai.events.ToolCompleted.of`.
function blocks(own items: (string | image | audio | video | pdf | Text | Media)[]) -> Block[] {
    own out: Block[] = [];
    for (own item in items) {
        match (own item) {
            own text: string => {
                out.push(Text { text: text });
                null
            },
            own block: Block => {
                out.push(own block);
                null
            },
            own media: image | audio | video | pdf => {
                out.push(Media.new(own media));
                null
            },
        };
    }
    out
}

/// The readable projection of a block list: `Text` blocks as written, each
/// `Media` block as a `[image]`-style placeholder, joined in order.
function text(content: Block[]) -> string {
    own out = "";
    for (borrow block in content) {
        match (block) {
            borrow t: Text => {
                out = `${out}${t.text}`;
                null
            },
            borrow m: Media => {
                out = `${out}[${m.kind()}]`;
                null
            },
        };
    }
    out
}

/// Why the model stopped. `ToolUse` means the turn ended with tool calls the
/// runner must execute before the next turn.
enum StopReason {
    Complete,
    ToolUse,
    MaxTokens,
    Refused,
    /// The attempt threw; see `ModelTurn.error`.
    Failed,
}
