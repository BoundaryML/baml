#!/usr/bin/env python3

import typer
from rich.console import Console

from oncall.cli import app as oncall_app

# Initialize Typer app and Rich console
app = typer.Typer(help="BAML CLI tool for development tasks")
app.add_typer(oncall_app, name="oncall")

# Global state for CI mode
class State:
    ci: bool = False

state = State()
console = Console()

@app.callback()
def main(ci: bool = typer.Option(False, "--ci", help="Run in CI mode (non-interactive)")):
    """
    BAML CLI tool for development tasks.
    """
    state.ci = ci
    global console
    console = Console(force_terminal=not state.ci)

if __name__ == "__main__":
    app()
