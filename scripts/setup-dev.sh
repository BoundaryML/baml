#!/bin/bash
set -e

echo "🚀 Setting up BAML development environment with mise..."

GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

if ! command -v mise &> /dev/null; then
    echo -e "${YELLOW}📦 Installing mise (tool version manager)...${NC}"

    curl https://mise.jdx.dev/install.sh | sh

    export PATH="$HOME/.local/bin:$PATH"

    echo -e "${GREEN}✅ mise installed successfully${NC}"
else
    echo -e "${GREEN}✅ mise already installed${NC}"
fi

echo -e "${YELLOW}📦 Trusting mise configuration...${NC}"
mise trust

echo -e "${YELLOW}📦 Installing all development tools...${NC}"
mise install

if command -v brew &> /dev/null; then
    if ! brew list libyaml &> /dev/null; then
        echo -e "${YELLOW}📦 Installing libyaml (required for Ruby psych extension)...${NC}"
        brew install libyaml
        echo -e "${GREEN}✅ libyaml installed${NC}"
    fi

    if ! brew list openssl@3 &> /dev/null; then
        echo -e "${YELLOW}📦 Installing openssl@3 (required for Ruby)...${NC}"
        brew install openssl@3
        echo -e "${GREEN}✅ openssl@3 installed${NC}"
    fi
fi

if command -v ruby &> /dev/null; then
    if ! gem list bundler -i &> /dev/null; then
        echo -e "${YELLOW}📦 Installing bundler...${NC}"
        gem install bundler
        echo -e "${GREEN}✅ bundler installed${NC}"
    fi
fi

if command -v pnpm &> /dev/null; then
    echo -e "${YELLOW}📦 Installing node dependencies...${NC}"
    pnpm install
    echo -e "${GREEN}✅ node dependencies installed${NC}"
fi

MISE_BASH_ACTIVATION='# mise activation
if command -v mise &> /dev/null; then
    eval "$(mise activate bash --shims)"
    eval "$(mise activate bash)"
elif [ -f ~/.local/bin/mise ]; then
    export PATH="$HOME/.local/bin:$PATH"
    eval "$(~/.local/bin/mise activate bash --shims)"
    eval "$(~/.local/bin/mise activate bash)"
fi'

MISE_ZSH_ACTIVATION='# mise activation
if command -v mise &> /dev/null; then
    eval "$(mise activate zsh --shims)"
    eval "$(mise activate zsh)"
elif [ -f ~/.local/bin/mise ]; then
    export PATH="$HOME/.local/bin:$PATH"
    eval "$(~/.local/bin/mise activate zsh --shims)"
    eval "$(~/.local/bin/mise activate zsh)"
fi'

if [ -f ~/.bashrc ]; then
    if ! grep -q 'mise activate' ~/.bashrc; then
        echo "$MISE_BASH_ACTIVATION" >> ~/.bashrc
        echo -e "${GREEN}✅ Added mise activation to ~/.bashrc${NC}"
    fi
fi

if [ -f ~/.zshrc ]; then
    if ! grep -q 'mise activate' ~/.zshrc; then
        echo "$MISE_ZSH_ACTIVATION" >> ~/.zshrc
        echo -e "${GREEN}✅ Added mise activation to ~/.zshrc${NC}"
    fi
fi

if command -v mise &> /dev/null; then
    if [ -n "$BASH_VERSION" ]; then
        eval "$(mise activate bash --shims)"
        eval "$(mise activate bash)"
    elif [ -n "$ZSH_VERSION" ]; then
        eval "$(mise activate zsh --shims)"
        eval "$(mise activate zsh)"
    fi
elif [ -f ~/.local/bin/mise ]; then
    export PATH="$HOME/.local/bin:$PATH"
    if [ -n "$BASH_VERSION" ]; then
        eval "$(~/.local/bin/mise activate bash --shims)"
        eval "$(~/.local/bin/mise activate bash)"
    elif [ -n "$ZSH_VERSION" ]; then
        eval "$(~/.local/bin/mise activate zsh --shims)"
        eval "$(~/.local/bin/mise activate zsh)"
    fi
fi

echo ""
echo -e "${GREEN}🔍 Verifying installations:${NC}"
echo -e "  Rust:        $(rustc --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  Go:          $(go version 2>/dev/null | cut -d' ' -f3 | sed 's/go//' || echo 'not installed')"
echo -e "  Python:      $(python --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  Ruby:        $(ruby -v 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  Node:        $(node --version 2>/dev/null || echo 'not installed')"
echo -e "  pnpm:        $(pnpm --version 2>/dev/null || echo 'not installed')"
echo -e "  cargo-watch: $(cargo-watch --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  wasm-pack:   $(wasm-pack --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  cargo-watch: $(cargo-watch --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  uv:          $(uv --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  ruff:        $(ruff --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"
echo -e "  maturin:     $(maturin --version 2>/dev/null | cut -d' ' -f2 || echo 'not installed')"

echo ""
echo -e "${GREEN}🎉 Development environment setup complete!${NC}"
echo ""
echo "You can now work in:"
echo "  cd baml_language && cargo test --lib"
echo "  cd typescript2 && pnpm install"

echo ""
echo -e "${YELLOW}⚠️  IMPORTANT: Please restart your shell or run 'source ~/.zshrc' or 'source ~/.bashrc' before continuing!${NC}"