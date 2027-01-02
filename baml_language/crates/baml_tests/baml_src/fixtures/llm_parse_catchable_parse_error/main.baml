// Regression test for B-625.
//
// `sap.parse` is a purely local, network-free parse of an existing JSON
// string into the function's return type. A schema mismatch (e.g. a currency
// value outside the `Currency` enum) is a *parse* failure and must surface as
// the parse-flavored `baml.errors.ParseError`, catchable by user code.
//
// Before the fix, its effective throws-set was `baml.errors.LlmClient`
// (shared with the network/streaming path), so the documented
// `catch (baml.errors.ParseError)` pattern was flagged E0063 `unreachable arm`.
//
global GPT4o = openai.ResponsesClient.new(
    model = "gpt-4o",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

enum Currency {
    USD
    EUR
}

class Invoice {
    currency: Currency
    amount: float
}

function ExtractInvoice_spec(text: string) -> ai.FunctionSpec<Invoice> {
    ai.FunctionSpec<Invoice> {
        spec_name: "ExtractInvoice",
        target_function: ExtractInvoice,
        args: { "text": text },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`extract an invoice from ${text}`,
    }
}

function ExtractInvoice(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Invoice {
    ExtractInvoice_spec(text = text).call(client = own client, on_event = own on_event)
}

function ExtractInvoice_parse(json: string) -> Invoice {
    sap.parse<Invoice>(json)
}

// The documented pattern: parse an existing JSON payload locally and fall back
// on a parse error. The `baml.errors.ParseError` arm must be reachable.
function TryExtract(json: string) -> Invoice? {
    ExtractInvoice_parse(json) catch (_) {
        baml.errors.ParseError { message } => null,
    }
}
