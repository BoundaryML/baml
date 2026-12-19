function resolve_credential(cred: root.Credential?, env_fallback: string?) -> string? {
    let explicit: string? = match (cred) {
        let literal: string => root.internal._configured(literal),
        let named: baml.env.Ref => root.internal._configured(named.get() ?? ""),
        null => null,
    };
    if let value: string = explicit {
        return value;
    }
    if let fallback: string = env_fallback {
        return root.internal._configured(baml.env.get(fallback) ?? "");
    }
    null
}

function redact_url_secrets(text: string) -> string {
    root.internal._sanitize_text(text)
}

function transport_failure(provider: string, error: baml.errors.Io) -> root.errors.NetworkFailure {
    root.errors.NetworkFailure {
        status_code: null,
        provider: provider,
        detail: `transport failed before a response arrived: ${redact_url_secrets(error.message)}`,
        raw_body: null,
    }
}

function sse_failure(provider: string, error: baml.errors.Io) -> root.errors.Failure {
    let marker = "SSE request failed with status ";
    if (error.message.starts_with(marker)) {
        let rest = error.message.slice(marker.length(), error.message.length());
        if let separator: int = rest.index_of(":") {
            let status = baml.Int.parse(rest.slice(0, separator).trim()) catch_all (e) {
                _ => 0,
            };
            if (status > 0) {
                return root.errors.classify_http(
                    provider,
                    status,
                    rest.slice(separator + 1, rest.length()).trim(),
                );
            }
        }
    }
    transport_failure(provider, error)
}

function redact_request_headers(headers: map<string, string>) -> map<string, string> {
    let out: map<string, string> = {};
    for (let (let name, let value) in headers.entries()) {
        let _ = out.set(name, root.internal._sanitize_request_header(name, value));
    }
    out
}

function credential_sources(cred: root.Credential?, canonical_env: string?) -> string {
    let names: string[] = [];
    if let named: baml.env.Ref = cred {
        names.push(named.name);
    }
    if let canonical: string = canonical_env {
        names.push(canonical);
    }
    if (names.length() == 0) {
        "(no environment variable was named)"
    } else {
        names.join(", ")
    }
}

function unset_credentials_note(options: map<string, root.Credential?>) -> string {
    let unset: string[] = [];
    for (let (let option, let entry_value) in options.entries()) {
        if let named: baml.env.Ref = entry_value {
            if (resolve_credential(named, null) == null) {
                unset.push(`${option} (env.${named.name})`);
            }
        }
    }
    if (unset.length() == 0) {
        ""
    } else {
        ` (unset or blank, so not used: ${unset.join(", ")})`
    }
}

function send_as<T>(req: baml.http.Request, provider: string) -> T {
    let resp = baml.http.send(req) catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
        let io: baml.errors.Io => throw transport_failure(provider, io),
        _ => throw e,
    };
    let text = resp.text() catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw root.errors.NetworkFailure {
                status_code: null,
                provider: provider,
                detail: "the response body could not be read completely",
                raw_body: null,
            };
        },
    };
    if (!resp.ok()) {
        throw root.errors.classify_http(provider, resp.status_code, text, headers = resp.headers);
    }
    baml.json.decode<T>(text) catch_all (e) {
        let parse => {
            throw root.errors.InvalidResponse {
                provider: provider,
                message: parse.to_string(),
                raw_body: text,
                status_code: resp.status_code,
            };
        },
    }
}

class SentAs<T> {
    value: T,
    call: root.events.ModelCall,
}

function send_as_with_wire<T>(
    req: baml.http.Request,
    model: root.events.ModelKey,
    capture_wire: bool = true,
) -> SentAs<T> {
    let provider = model.provider;
    let started = baml.time.Instant.now();
    let resp = baml.http.send(req) catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
        let io: baml.errors.Io => throw transport_failure(provider, io),
        _ => throw e,
    };
    let text = resp.text() catch_all (e) {
        let timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw root.errors.NetworkFailure {
                status_code: null,
                provider: provider,
                detail: "the response body could not be read completely",
                raw_body: null,
            };
        },
    };
    if (!resp.ok()) {
        throw root.errors.classify_http(provider, resp.status_code, text, headers = resp.headers);
    }
    let value = baml.json.decode<T>(text) catch_all (e) {
        let parse => {
            throw root.errors.InvalidResponse {
                provider: provider,
                message: parse.to_string(),
                raw_body: text,
                status_code: resp.status_code,
            };
        },
    };
    let call = root.events.ModelCall {
        resolved_model: model,
        usage: null,
        timing: root.events.Timing {
            start_time: started,
            duration: started.elapsed(),
            ttft: null,
        },
        http_request: if (capture_wire) {
            baml.http.Request {
                method: req.method,
                url: redact_url_secrets(req.url),
                headers: redact_request_headers(req.headers),
                body: req.body,
            }
        } else {
            null
        },
        http_response: root.events.HttpResponse {
            status: resp.status_code,
            headers: resp.headers,
            body: if (capture_wire) { text } else { null },
        },
        sse_responses: null,
    };
    SentAs {
        value: value,
        call: call,
    }
}

function render_output_format(t: reflect.Type) -> string throws reflect.errors.CompilationError {
    root.internal.validate_output_type(t);
    root.internal.render_output_format(t)
}

class ResolvedMedia {
    url: string?,
    base64: string?,
    mime_type: string,
}

function resolve_media(media: baml.media.Media, fetch_url: bool) -> ResolvedMedia {
    root.internal._resolve_media_content(
        media.url(),
        root.internal._held_base64(media, fetch_url),
        media.effective_mime_type(),
        fetch_url,
    )
}

function resolve_media_preview(media: baml.media.Media) -> ResolvedMedia {
    root.internal._resolve_media_preview_content(
        media.url(),
        root.internal._held_base64(media, false),
        media.effective_mime_type(),
    )
}

function merge_request_body(base: baml.json.json, overrides: baml.json.json?) -> baml.json.json {
    match (overrides) {
        null => base,
        _ => root.internal._merge_json(base, overrides),
    }
}

function prompt_blocks(message: root.PromptMessage) -> root.content.Block[] {
    let out: root.content.Block[] = [];
    let rejoin = false;
    for (let part in message.parts) {
        match (part) {
            let text: string => {
                let joined = false;
                if (rejoin) {
                    if let last: root.content.Text = out.at(out.length() - 1) {
                        last.text = `${last.text}${text}`;
                        joined = true;
                    }
                }
                if (!joined) {
                    out.push(root.content.Text { text: text });
                }
                rejoin = false;
                null
            },
            let media: root.MediaPart => {
                out.push(root.content.Media {
                    media: media,
                    provider_id: null,
                    revised_prompt: null,
                });
                rejoin = false;
                null
            },
            let delimiter: root.CacheDelimiter => {
                rejoin = true;
                null
            },
        };
    }
    out
}

function prompt_parts(
    message: root.PromptMessage,
    default_cache_args: baml.json.json = null,
) -> root.PromptPart[] {
    let out: root.PromptPart[] = [];
    let trim_next = false;
    let rejoin = false;
    for (let part in message.parts) {
        match (part) {
            let text: string => {
                let piece = if (trim_next) { text.trim_start() } else { text };
                let joined = false;
                if (rejoin) {
                    if let last: string = out.at(out.length() - 1) {
                        let _ = out.pop();
                        out.push(`${last}${piece}`);
                        joined = true;
                    }
                }
                if (!joined && piece != "") {
                    out.push(piece);
                }
                trim_next = false;
                rejoin = false;
                null
            },
            let media: root.MediaPart => {
                out.push(media);
                trim_next = false;
                rejoin = false;
                null
            },
            let delimiter: root.CacheDelimiter => {
                let args = if (delimiter.args == null) {
                    default_cache_args
                } else {
                    delimiter.args
                };
                if (args == null) {
                    rejoin = !trim_next;
                } else {
                    if let last: string = out.at(out.length() - 1) {
                        let _ = out.pop();
                        let trimmed = last.trim_end();
                        if (trimmed != "") {
                            out.push(trimmed);
                        }
                    }
                    out.push(root.CacheDelimiter { args: args });
                    trim_next = true;
                    rejoin = false;
                }
                null
            },
        };
    }
    out
}

function tool_name(j: root.Journal, id: string) -> string? {
    for (let event in j.entries()) {
        if let assistant: root.events.AssistantMessage = event {
            for (let block in assistant.content) {
                if let use: root.content.ToolUse = block {
                    if (use.id == id) {
                        return use.name;
                    }
                }
            }
        }
    }
    null
}

function degrade_tool_media(j: root.Journal, carries: string[]) -> root.Journal {
    let out: root.events.Event[] = [];
    let attached: root.content.Block[] = [];
    for (let event in j.entries()) {
        match (event) {
            let completed: root.events.ToolCompleted => {
                let inline: root.content.Block[] = [];
                let moved: root.content.Block[] = [];
                for (let block in completed.content) {
                    match (block) {
                        let text: root.content.Text => {
                            inline.push(text);
                            null
                        },
                        let media: root.content.Media => {
                            if (carries.includes(media.kind())) {
                                inline.push(media);
                            } else {
                                moved.push(media);
                            }
                            null
                        },
                    };
                }
                if (moved.length() > 0) {
                    if (inline.length() == 0) {
                        inline.push(root.content.Text {
                            text: root.content.text(moved),
                        });
                    }
                    let tool = tool_name(j, completed.id) ?? completed.id;
                    attached.push(root.content.Text {
                        text: "attached from the result of tool `" + tool + "`",
                    });
                    for (let block in moved) {
                        attached.push(block);
                    }
                }
                out.push(root.events.ToolCompleted {
                    id: completed.id,
                    content: inline,
                });
                null
            },
            let failed: root.events.ToolFailed => {
                out.push(failed);
                null
            },
            _ => {
                if (attached.length() > 0) {
                    out.push(root.events.UserMessage {
                        content: attached,
                        metadata: {},
                    });
                    attached = [];
                }
                out.push(event);
                null
            },
        };
    }
    if (attached.length() > 0) {
        out.push(root.events.UserMessage {
            content: attached,
            metadata: {},
        });
    }
    root.Journal { log: out }
}

function sanitize_for_client(
    j: root.Journal,
    provider: string,
    requested_model: string,
) -> root.Journal {
    let out: root.events.Event[] = [];
    let pending: string[] = [];
    for (let event in j.entries()) {
        match (event) {
            let assistant: root.events.AssistantMessage => {
                root.internal._flush_orphaned_calls(out, pending);
                let same_model = assistant.resolved_model?.provider == provider
                    && assistant.requested_model == requested_model;
                let blocks = root.internal._wire_blocks(assistant.content, same_model);
                if (blocks.length() > 0) {
                    out.push(root.events.AssistantMessage {
                        content: blocks,
                        resolved_model: assistant.resolved_model,
                        requested_model: assistant.requested_model,
                    });
                    for (let block in blocks) {
                        if let use: root.content.ToolUse = block {
                            pending.push(use.id);
                        }
                    }
                    null
                } else {
                    null
                };
                null
            },
            let user: root.events.UserMessage => {
                root.internal._flush_orphaned_calls(out, pending);
                out.push(user);
                null
            },
            let completed: root.events.ToolCompleted => {
                root.internal._resolve_pending_call(pending, completed.id);
                out.push(completed);
                null
            },
            let failed: root.events.ToolFailed => {
                root.internal._resolve_pending_call(pending, failed.id);
                out.push(failed);
                null
            },
            _ => {
                out.push(event);
                null
            },
        };
    }
    root.internal._flush_orphaned_calls(out, pending);
    root.Journal { log: out }
}
