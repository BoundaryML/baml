// Specs whose output types contain `image` compile end-to-end:
// plain image, image[], and (image | string)[] outputs. The `openai-images/`
// shorthand constructs openai.ImageClient, whose turns carry media blocks that
// the runner builds these output types from.

function GenerateImage_spec(prompt: string) -> ai.FunctionSpec<image> {
  ai.FunctionSpec<image> {
    spec_name: "GenerateImage",
    target_function: GenerateImage,
    args: { "prompt": prompt },
    default_client: openai.ImageClient.new(model = "gpt-image-1"),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: root.spec_support.prompt_template`
    Generate an image for this prompt:
    ${prompt}
  `,
  }
}

function GenerateImage(prompt: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> image {
  GenerateImage_spec(prompt = prompt).call(client = own client, on_event = own on_event)
}

function GenerateImageSet_spec(prompt: string) -> ai.FunctionSpec<image[]> {
  ai.FunctionSpec<image[]> {
    spec_name: "GenerateImageSet",
    target_function: GenerateImageSet,
    args: { "prompt": prompt },
    default_client: openai.ImageClient.new(model = "gpt-image-1"),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: root.spec_support.prompt_template`
    Generate multiple distinct image outputs for this prompt:
    ${prompt}
  `,
  }
}

function GenerateImageSet(prompt: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> image[] {
  GenerateImageSet_spec(prompt = prompt).call(client = own client, on_event = own on_event)
}

function GenerateMixedImageNarrative_spec(prompt: string) -> ai.FunctionSpec<(image | string)[]> {
  ai.FunctionSpec<(image | string)[]> {
    spec_name: "GenerateMixedImageNarrative",
    target_function: GenerateMixedImageNarrative,
    args: { "prompt": prompt },
    default_client: openai.ResponsesClient.new(model = "gpt-4.1"),
    toolbox: ai.tools.Toolbox.new([]),
    prompt_template: root.spec_support.prompt_template`
    Generate a short narrative with text captions and image outputs for:
    ${prompt}

    ${ctx.output_format()}
  `,
  }
}

function GenerateMixedImageNarrative(prompt: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> (image | string)[] {
  GenerateMixedImageNarrative_spec(prompt = prompt).call(client = own client, on_event = own on_event)
}
