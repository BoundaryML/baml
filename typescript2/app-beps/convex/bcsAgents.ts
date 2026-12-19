export const KNOWN_AGENTS: Record<string, { name: string; github: string; what: string; aliases: string[] }> = {
  claude: {
    name: "Claude",
    github: "claude",
    what: "Claude Code, or Claude anywhere",
    aliases: ["claude-code", "claudecode", "anthropic"],
  },
  codex: {
    name: "Codex",
    github: "codex",
    what: "OpenAI Codex, or ChatGPT",
    aliases: ["openai", "openai-codex", "codex-cli", "chatgpt", "gpt"],
  },
  gemini: {
    name: "Gemini",
    github: "gemini-cli",
    what: "Gemini CLI, or Gemini anywhere",
    aliases: ["gemini-cli", "google", "google-gemini"],
  },
  cursor: { name: "Cursor", github: "cursor", what: "Cursor's agent", aliases: ["cursor-agent"] },
  copilot: {
    name: "Copilot",
    github: "github",
    what: "GitHub Copilot",
    aliases: ["github-copilot", "gh-copilot"],
  },
};

export const KNOWN_AGENT_IDS = Object.keys(KNOWN_AGENTS).join(", ");

export function normalizeAgent(given: string): string {
  const id = given.trim().toLowerCase().replace(/[\s_]+/g, "-");
  const known = Object.entries(KNOWN_AGENTS).find(([, agent]) => agent.aliases.includes(id));
  return known ? known[0] : id;
}

export const AGENT_ID = /^[a-z0-9][a-z0-9-]{0,31}$/;

export function agentName(id: string): string {
  return KNOWN_AGENTS[id]?.name ?? id;
}
