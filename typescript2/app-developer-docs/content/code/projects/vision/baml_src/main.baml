// docs:start ask-image
global Vision = openai.ResponsesClient.new(model = "gpt-4.1-mini", api_key = env.OPENAI_API_KEY);

/// Fills `ai.FunctionSpec.prompt_template` from a `prompt` template.
function from_prompt(
    render: (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError,
) -> (ai.OutputFormat) -> ai.Prompt throws ai.errors.PromptRenderError {
    (output_format: ai.OutputFormat) -> {
        render(ai.Context {
            client: ai.ContextClient {
                name: "",
                provider: "",
                default_role: "user",
                allowed_roles: ["system", "user", "assistant"],
            },
            tags: {},
            _output_format: output_format,
        })
    }
}

function ask_image_spec(photo: image, question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ask_image",
        target_function: ask_image,
        args: { "photo": photo, "question": question },
        default_client: Vision,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`
            ${role("system")}
            Answer the user's question about the image.
            ${role("user")}
            ${question}
            ${photo}
        `),
    }
}

function ask_image(photo: image, question: string, client: ai.Client? = null) -> string {
    ask_image_spec(photo = photo, question = question).call(client = client)
}

// docs:end ask-image

// docs:start ask-receipt
function ask_receipt() -> string {
    own photo = image.from_file("receipt.png", "image/png");
    ask_image(photo, "Which items on this receipt are drinks?")
}

// docs:end ask-receipt

// docs:start context
function ask_with_context_spec(
    photo: image,
    context: string,
    question: string,
) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ask_with_context",
        target_function: ask_with_context,
        args: { "photo": photo, "context": context, "question": question },
        default_client: Vision,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`
            ${role("system")}
            Answer the user's question using the image and supplied context.
            ${role("user")}
            Context: ${context}
            Image: ${photo}
            Question: ${question}
        `),
    }
}

function ask_with_context(
    photo: image,
    context: string,
    question: string,
    client: ai.Client? = null,
) -> string {
    ask_with_context_spec(photo = photo, context = context, question = question)
        .call(client = client)
}

function ask_receipt_with_context() -> string {
    ask_with_context(
        image.from_file("receipt.png", "image/png"),
        "I need to split the drinks from the food on this receipt.",
        "What is the total for drinks, before tax?",
    )
}

// docs:end context

// docs:start compare-images
function compare_images_spec(before: image, after: image) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "compare_images",
        target_function: compare_images,
        args: { "before": before, "after": after },
        default_client: Vision,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`
            ${role("system")}
            Compare the receipts. Identify items that were added or removed.
            ${role("user")}
            Before: ${before}
            After: ${after}
        `),
    }
}

function compare_images(before: image, after: image, client: ai.Client? = null) -> string {
    compare_images_spec(before = before, after = after).call(client = client)
}

function compare_receipts() -> string {
    compare_images(
        image.from_file("receipt.png", "image/png"),
        image.from_file("receipt-updated.png", "image/png"),
    )
}

// docs:end compare-images

// docs:start image-list
class LabeledImage {
    label: string,
    photo: image,
}

function ask_images_spec(photos: LabeledImage[], question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ask_images",
        target_function: ask_images,
        args: { "photos": photos, "question": question },
        default_client: Vision,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`
            ${role("system")}
            Answer the user's question using the labeled images.
            ${role("user")}
            ${question}
            ${photos}
        `),
    }
}

function ask_images(photos: LabeledImage[], question: string, client: ai.Client? = null) -> string {
    ask_images_spec(photos = photos, question = question).call(client = client)
}

// docs:end image-list

// docs:start image-list-loop
function ask_images_loop_spec(photos: LabeledImage[], question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ask_images_loop",
        target_function: ask_images_loop,
        args: { "photos": photos, "question": question },
        default_client: Vision,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(
            prompt`
        ${role("system")}
        Answer the user's question using the labeled images.
        ${role("user")}
        ${question}
        ${for (own item in photos)}
        ${item.label}:
        ${item.photo}
        ${endfor}
    `,
        ),
    }
}

function ask_images_loop(
    photos: LabeledImage[],
    question: string,
    client: ai.Client? = null,
) -> string {
    ask_images_loop_spec(photos = photos, question = question).call(client = client)
}

// docs:end image-list-loop

// docs:start image-list-call
function compare_labeled_receipts() -> string {
    ask_images(
        [
            LabeledImage {
                label: "Original receipt",
                photo: image.from_file("receipt.png", "image/png"),
            },
            LabeledImage {
                label: "Updated receipt",
                photo: image.from_file("receipt-updated.png", "image/png"),
            },
        ],
        "Which items changed between these receipts?",
    )
}

// docs:end image-list-call

// docs:start receipt-type
class ReceiptItem {
    name: string,
    quantity: int?,
    @sap.Description(text = "Line total, before tax.")
    price: float?,
}

class Receipt {
    merchant: string?,
    items: ReceiptItem[],
    total: float?,
    @sap.Description(text = "Currency code, if shown on the receipt.")
    currency: string?,
}

// docs:end receipt-type

// docs:start extract
function read_receipt_spec(photo: image) -> ai.FunctionSpec<Receipt> {
    ai.FunctionSpec<Receipt> {
        spec_name: "read_receipt",
        target_function: read_receipt,
        args: { "photo": photo },
        default_client: Vision,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`
            ${role("system")}
            Extract the merchant, items, total, and currency from the receipt.
            Use null for missing or unreadable fields. Do not guess.
            ${ctx.output_format()}
            ${role("user")}
            ${photo}
        `),
    }
}

function read_receipt(photo: image, client: ai.Client? = null) -> Receipt {
    read_receipt_spec(photo = photo).call(client = client)
}

// docs:end extract

// docs:start use-result
function receipt_summary() -> string {
    own receipt = read_receipt(image.from_file("receipt.png", "image/png"));
    own names = receipt.items.map((item) -> { item.name }).join(", ");
    own total = receipt.total?.to_string() ?? "unreadable";
    `Items: ${names}. Total: ${total}.`
}

// docs:end use-result

// docs:start input-url
function read_url(url: string) -> Receipt {
    read_receipt(image.from_url(url, "image/png"))
}

// docs:end input-url

// docs:start input-file
function read_file(path: string) -> Receipt {
    read_receipt(image.from_file(path, "image/png"))
}

// docs:end input-file

// docs:start input-upload
function read_upload(base64_data: string, mime_type: string) -> Receipt {
    read_receipt(image.from_base64(base64_data, mime_type))
}

// docs:end input-upload

// docs:start openai
function read_with_openai() -> Receipt {
    own model = openai.ResponsesClient.new(model = "gpt-4.1-mini");
    read_receipt(image.from_file("receipt.png", "image/png"), client = model)
}

// docs:end openai

// docs:start anthropic
function read_with_anthropic() -> Receipt {
    own model = anthropic.Client.new(model = "claude-haiku-4-5");
    read_receipt(image.from_file("receipt.png", "image/png"), client = model)
}

// docs:end anthropic

// docs:start google
function read_with_google() -> Receipt {
    own model = google.GeminiClient.new(model = "gemini-2.5-flash");
    read_receipt(image.from_file("receipt.png", "image/png"), client = model)
}

// docs:end google

// docs:start compare-models
class ModelReceipt {
    model: string,
    receipt: Receipt,
}

function compare_models() -> ModelReceipt[] {
    own photo = image.from_file("receipt.png", "image/png");
    own models: ai.Client[] = [
        openai.ResponsesClient.new(model = "gpt-4.1-mini"),
        anthropic.Client.new(model = "claude-haiku-4-5"),
        google.GeminiClient.new(model = "gemini-2.5-flash"),
    ];
    models.map((model) -> {
        ModelReceipt {
            model: model.requested_model(),
            receipt: read_receipt(photo, client = model),
        }
    })
}

// docs:end compare-models

// docs:start custom-provider
global CustomVision = openai.GenericClient.new(
    model = "your-vision-model-id",
    base_url = env.VISION_BASE_URL,
    api_key = env.VISION_API_KEY,
);

function read_with_custom_provider() -> Receipt {
    read_receipt(
        image.from_file("receipt.png", "image/png"),
        client = CustomVision,
    )
}

// docs:end custom-provider

// docs:start local-provider
function read_with_local_model(model_id: string) -> Receipt {
    own model = openai.GenericClient.new(model = model_id, base_url = "http://localhost:8000/v1");
    read_receipt(image.from_file("receipt.png", "image/png"), client = model)
}

// docs:end local-provider

// docs:start cloudflare-types
class CloudflareMessage {
    role: string,
    content: string,
}

class CloudflareVisionInput {
    messages: CloudflareMessage[],
    image: string,
    stream: bool,
    max_tokens: int,
}

class CloudflareResult {
    response: string,
}

class CloudflareResponse {
    success: bool,
    result: CloudflareResult?,
    errors: json[],
}

// docs:end cloudflare-types

// docs:start cloudflare-client
class CloudflareVisionClient {
    account_id: string,
    api_token: ai.Credential,

    implements ai.Client {
        function requested_model(self) -> string {
            "llama-3.2-11b-vision-instruct"
        }

        function provider(self) -> string {
            "cloudflare"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            self.build_request(input, preview = true) catch_all (error) {
                _ => throw ai.errors.normalize(error),
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            {
                own request = self.build_request(input, preview = false).set_timeout(
                    baml.time.Duration.from_seconds(60),
                );
                own response = ai.wire.send_as<CloudflareResponse>(request, "cloudflare");
                self.to_turn(response)
            } catch_all (error) {
                _ => throw ai.errors.normalize(error),
            }
        }
    }

    function invalid_request(self, detail: string) -> ai.errors.InvalidRequest {
        ai.errors.InvalidRequest {
            provider: "cloudflare",
            status_code: null,
            detail,
            raw_body: null,
        }
    }

    function build_request(self, input: ai.ModelTurnInput, preview: bool) -> baml.http.Request {
        own has_history = input.journal.entries().some((event) -> {
            match (event) {
                own started: ai.events.RunStarted => false,
                _ => true,
            }
        });
        if (!input.toolbox.is_empty() || has_history) {
            throw self.invalid_request("This example supports single-turn prompts without tools.");
        }
        own prompt = (input.prompt)(ai.internal.build_output_format(input.output_type));
        own messages: CloudflareMessage[] = [];
        own image_data: string? = null;
        for (own message in prompt.messages()) {
            if (message.role != "system" && message.role != "user") {
                throw self.invalid_request("This example supports system and user messages.");
            }
            own text: string[] = [];
            for (own part in message.parts) {
                match (part) {
                    own value: string => {
                        text.push(value);
                    },
                    own photo: image => {
                        if (message.role != "user" || image_data != null) {
                            throw self
                                .invalid_request("Provide exactly one image, in a user message.");
                        }
                        own media = if (preview) {
                            ai.wire.resolve_media_preview(photo)
                        } else {
                            ai.wire.resolve_media(photo, fetch_url = true)
                        };
                        own data = media.base64
                            ?? throw ai.errors.PreviewUnsupported {
                                provider: "cloudflare",
                                detail: "Use a base64 image to preview this request.",
                            };
                        image_data = `data:${media.mime_type};base64,${data}`;
                    },
                    _ => {
                        throw self.invalid_request(
                            "This example accepts images, not audio, video, or PDFs.",
                        );
                    },
                };
            }
            messages.push(CloudflareMessage {
                role: message.role,
                content: text.join(""),
            });
        }
        own photo = image_data ?? throw self.invalid_request("Provide one image.");
        own token = if (preview) {
            "[redacted]"
        } else {
            ai.wire.resolve_credential(self.api_token, null)
                ?? throw self.invalid_request("Set CLOUDFLARE_API_TOKEN.")
        };
        baml.http.Request {
            method: "POST",
            url: `https://api.cloudflare.com/client/v4/accounts/${self.account_id}/ai/run/@cf/meta/llama-3.2-11b-vision-instruct`,
            headers: {
                "Authorization": `Bearer ${token}`,
                "Content-Type": "application/json",
            },
            body: baml.json.stringify(CloudflareVisionInput {
                messages,
                image: photo,
                stream: false,
                max_tokens: 2048,
            }),
        }
    }

    function to_turn(self, response: CloudflareResponse) -> ai.ModelTurn {
        if (!response.success) {
            throw self.invalid_request(baml.json.stringify(response.errors));
        }
        own result = response.result
            ?? throw ai.errors.ParseFailed {
                provider: "cloudflare",
                raw_output: baml.json.stringify(response),
            };
        ai.ModelTurn {
            child_turns: [],
            content: [
                ai.content.Text {
                    text: result.response,
                },
            ],
            stop_reason: ai.content.StopReason.Complete,
            calls: [],
        }
    }
}

// docs:end cloudflare-client

// docs:start cloudflare-use
function read_with_cloudflare(account_id: string) -> Receipt {
    own model = CloudflareVisionClient {
        account_id,
        api_token: env.CLOUDFLARE_API_TOKEN,
    };
    own photo = image.from_file("receipt.png", "image/png");
    read_receipt(photo, client = model)
}
// docs:end cloudflare-use
