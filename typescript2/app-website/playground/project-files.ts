/** The one BAML file of a website playground's project. */
export const MAIN_FILE = 'baml_src/main.baml';

/** Every file of a playground's project whose code is `code`. */
export function projectFiles(code: string): Record<string, string> {
  return {
    'baml.toml': '[package]\nname = "playground"\nsrc = "baml_src"\n',
    [MAIN_FILE]: code,
  };
}
