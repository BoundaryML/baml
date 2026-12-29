function Demo(name: string) -> (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError {
    prompt`
            Hello ${name}
            Goodbye
    `
}
