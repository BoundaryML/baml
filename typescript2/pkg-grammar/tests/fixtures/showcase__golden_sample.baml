// BAML golden sample: the file every highlighter port is checked against, and
// the sample shipped to registries (Shiki, Linguist). It compiles and its test
// passes on the current toolchain; keep it that way, keep it under 100
// columns, and extend it when the language grows a new surface.

// The return type of an LLM function is the schema the model must produce.
enum Priority {
    High,
    Low,
}

class LineItem {
    name: string,
    amount: float,
    priority: Priority,
}

class Invoice {
    @alias("seller")
    vendor: string,
    @description("invoice state")
    status: "draft" | "final",
    items: LineItem[],
    note: string?,
}

// Clients are ordinary values, wrapped to add retries and fallbacks.
global Fast = openai.ResponsesClient.new(model = "gpt-6-luna", api_key = env.OPENAI_API_KEY);

global Reliable = ai.clients.Retry.new(inner = Fast, max_attempts = 3);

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

function Extract_spec(raw: string) -> ai.FunctionSpec<Invoice> {
    ai.FunctionSpec<Invoice> {
        spec_name: "Extract",
        target_function: Extract,
        args: { "raw": raw },
        default_client: Reliable,
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: from_prompt(prompt`Extract the invoice. ${ctx.output_format()}\n${raw}`),
    }
}

function Extract(raw: string) -> Invoice {
    Extract_spec(raw).call()
}

global MAX_ATTEMPTS = 3;

class Queued {
}

class Retrying {
    attempt: int,
}

class Done {
    invoice: Invoice,
}

type Job = Queued | Retrying | Done;

interface Labeled {
    function label(self) -> string throws never;
}

class Report {
    jobs: Job[],
    implements Labeled {
        function label(self) -> string {
            `${self.jobs.length()} jobs, ${total(self.jobs)} billed`
        }
    }
}

function status(job: Job) -> string {
    match (job) {
        Queued => "queued",
        own Retrying { attempt: n } if n >= MAX_ATTEMPTS => "giving up",
        own Retrying { attempt: n } => `retry ${n}`,
        own d: Done => `done: ${d.invoice.vendor}`,
    }
}

function total(jobs: Job[]) -> float {
    jobs
        .filter_map((j) -> {
            if own d: Done = j {
                d.invoice
            } else {
                null
            }
        })
        .flat_map((inv) -> {
            inv.items
        })
        .reduce(
            (sum, item) -> {
                sum + item.amount
            },
            0.0,
        )
}

function extract_all(texts: string[]) -> Invoice[] {
    own limit = baml.spawn.Limit.new(4);
    own futures = texts.map((t) -> {
        spawn with limit { Extract(t) }
    });
    await baml.future.all(futures)
}

function parse_count(text: string) -> int {
    baml.Int.parse(text) catch (e) {
        baml.errors.ParseError => 0
    }
}

test "status and totals without calling the model" {
    own reply = `{"seller": "Acme", "status": "final", "items": [], "note": null}`;
    own inv = Extract_spec("raw").parse(reply);
    inv.items.push(LineItem { name: "srv", amount: 900.0, priority: Priority.High });
    own jobs: Job[] = [Queued {}, Retrying { attempt: 3 }, Done { invoice: inv }];
    assert.equal(
        jobs.map((j) -> {
            status(j)
        }),
        ["queued", "giving up", "done: Acme"],
    );
    assert.equal(Report { jobs: jobs }.label(), "3 jobs, 900.0 billed");
    assert.equal(parse_count("x"), 0)
}
