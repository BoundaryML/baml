global AiGatewayImagenImageClient = openai.ResponsesClient.new(model = "google/imagen-4.0-fast-generate-001", api_key = env.AI_GATEWAY_API_KEY);

function generate_image(thing: string) -> image {
    own client = AiGatewayImagenImageClient;
    run(client, prompt`
        Create an image from this prompt:

        ${thing}

        ${ctx.output_format()}
    `)
}
