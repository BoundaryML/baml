const GPT4o = openai.ResponsesClient.new(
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
        default_client: ai.clients.resolve(GPT4o),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`classify ${text}`,
    }
}

function ClassifySentiment(text: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> Sentiment {
    ClassifySentiment_spec(text = text).call(client = client, on_event = on_event)
}

function GenerateTests_spec(count: int, topic: string) -> ai.FunctionSpec<string[]> {
    ai.FunctionSpec<string[]> {
        spec_name: "GenerateTests",
        target_function: GenerateTests,
        args: { "count": count, "topic": topic },
        default_client: ai.clients.resolve(GPT4o),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`generate ${count} tests about ${topic}`,
    }
}

function GenerateTests(count: int, topic: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string[] {
    GenerateTests_spec(count = count, topic = topic).call(client = client, on_event = on_event)
}

function GenerateTests_parse(json: string) -> string[] {
    sap.parse<string[]>(json)
}

testset "test" {
    let topics = ["happy", "sad"];
    for (let sentiments in topics) {
        testset sentiments {
            let req = baml.http.fetch("http://localhost:8000/" + sentiments);
            let data = req.text();
            let tests = GenerateTests_parse(data);
            for (let ex in tests) {
                test ex {
                    let result = ClassifySentiment("hi");
                    assert.equal(result.feeling, "positive");
                }
            }
        }
    }

    testset "vibes" {
        let topics = ["happy", "sad"];
        for (let sentiments in topics) {
            testset sentiments {
                let tests = GenerateTests(5, sentiments);
                for (let ex in tests) {
                    test ex {
                        let result = ClassifySentiment("hi");
                        assert.equal(result.feeling, "positive");
                    }
                }
            }
        }
    }
}

function Foo() -> string | image {
    let x = "foo";
    let y = 2;
    for (let i = 0; i < y; i += 1) {
        x = "hi:  " + x
    }
    x
}

function ClassifySentiment2_spec(text: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "ClassifySentiment2",
        target_function: ClassifySentiment2,
        args: { "text": text },
        default_client: ai.clients.resolve(GPT4o),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`classify ${text}`,
    }
}

function ClassifySentiment2(text: string, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    ClassifySentiment2_spec(text = text).call(client = client, on_event = on_event)
}
