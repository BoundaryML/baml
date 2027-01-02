global GPT4o = openai.ResponsesClient.new(
    model = "gpt-4o",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

class Sentiment {
    feeling: string
    confidence: float
    reasoning: string
}

function ClassifySentiment_spec(text: string) -> ai.FunctionSpec<Sentiment> {
    ai.FunctionSpec<Sentiment> {
        spec_name: "ClassifySentiment",
        target_function: ClassifySentiment,
        args: { "text": text },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`classify ${text}`,
    }
}

function ClassifySentiment(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> Sentiment {
    ClassifySentiment_spec(text = text).call(client = own client, on_event = own on_event)
}

function GenerateTests_spec(count: int, topic: string) -> ai.FunctionSpec<string[]> {
    ai.FunctionSpec<string[]> {
        spec_name: "GenerateTests",
        target_function: GenerateTests,
        args: { "count": count, "topic": topic },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`generate ${count} tests about ${topic}`,
    }
}

function GenerateTests(count: int, topic: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string[] {
    GenerateTests_spec(count = count, topic = topic).call(client = own client, on_event = own on_event)
}

function GenerateTests_parse(json: string) -> string[] {
    sap.parse<string[]>(json)
}

testset "test" {
    own topics = ["happy", "sad"];
    for (borrow sentiments in topics) {
        testset sentiments {
            own req = baml.http.fetch("http://localhost:8000/" + sentiments);
            own data = req.text();
            own tests = GenerateTests_parse(data);
            for (borrow ex in tests) {
                test ex {
                    own result = ClassifySentiment("hi");
                    assert.equal(result.feeling, "positive");
                }
            }
        }
    }

    testset "vibes" {
        own topics = ["happy", "sad"];
        for (borrow sentiments in topics) {
            testset sentiments {
                own tests = GenerateTests(5, sentiments);
                for (borrow ex in tests) {
                    test ex {
                        own result = ClassifySentiment("hi");
                        assert.equal(result.feeling, "positive");
                    }
                }
            }
        }
    }
}

function Foo() -> string | image {
    own x = "foo";
    own y = 2;
    for (own i = 0; i < y; i += 1) {
        x = "hi:  " + x
    }
    x
}

function ClassifySentiment2_spec(text: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ClassifySentiment2",
        target_function: ClassifySentiment2,
        args: { "text": text },
        default_client: ai.clients.resolve(openai.ResponsesClient.new(
            model = "gpt-4o",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        )),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`classify ${text}`,
    }
}

function ClassifySentiment2(text: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    ClassifySentiment2_spec(text = text).call(client = own client, on_event = own on_event)
}
