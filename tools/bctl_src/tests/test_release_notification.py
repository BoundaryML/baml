"""Release notices distinguish wrapper publication from later language gates."""

import importlib.util
import os
import sys
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import Mock, patch

import pytest


@pytest.fixture
def notifier(monkeypatch):
    tools = Path(__file__).resolve().parents[2]
    monkeypatch.syspath_prepend(str(tools))
    spec = importlib.util.spec_from_file_location(
        "release_notifier", tools / "notify-release-failure.py"
    )
    module = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, module)
    spec.loader.exec_module(module)
    return module


@pytest.mark.parametrize("changed", [None, "false", ""])
def test_unchanged_wrapper_has_no_notice(notifier, changed):
    environment = {} if changed is None else {"WRAPPER_CHANGED": changed}
    with patch.dict(os.environ, environment, clear=True):
        assert notifier.wrapper_release_notice("BoundaryML/baml") is None


@pytest.mark.parametrize("language_succeeded", ["true", "false"])
def test_published_wrapper_is_included_in_slack_message(notifier, language_succeeded):
    environment = {
        "GITHUB_REPOSITORY": "BoundaryML/baml",
        "GITHUB_RUN_ID": "123",
        "GITHUB_RUN_ATTEMPT": "1",
        "GITHUB_WORKFLOW_REF": "BoundaryML/baml/.github/workflows/release-baml-language.yml@refs/heads/canary",
        "GH_TOKEN": "test-github-token",
        "SLACK_CHANNEL": "#test",
        "SLACK_BOT_TOKEN": "test-slack-token",
        "VERSION": "0.30.0",
        "CHANNEL": "canary",
        "RELEASE_SUCCEEDED": language_succeeded,
        "WRAPPER_CHANGED": "true",
        "WRAPPER_VERSION": "0.5.0",
        "WRAPPER_RELEASE_RESULT": "success",
        "WRAPPER_MANIFEST_RESULT": "success",
    }
    slack = Mock()
    with (
        patch.dict(os.environ, environment, clear=True),
        patch.object(notifier, "WebClient", return_value=slack),
        patch.object(
            notifier,
            "get_run_started_at",
            return_value=datetime(2026, 12, 1, tzinfo=timezone.utc),
        ),
        patch.object(notifier, "find_failures", return_value=[]),
        patch.object(notifier, "current_oncall_mentions", return_value=[]),
    ):
        assert notifier.main() == 0
    message = slack.chat_postMessage.call_args.kwargs
    assert message["channel"] == "#test"
    assert "baml-wrapper-0.5.0|0.5.0> is available" in message["text"]
    assert "baml self-update" in message["text"]
    assert "package manager" in message["text"]
    assert any(
        "baml-wrapper-0.5.0" in block.get("text", {}).get("text", "")
        for block in message["blocks"]
    )


@pytest.mark.parametrize(
    ("assets", "manifest"),
    [
        ("failure", "skipped"),
        ("success", "failure"),
        ("skipped", "skipped"),
        ("cancelled", "cancelled"),
    ],
)
def test_incomplete_publication_never_announces_availability(
    notifier, assets, manifest
):
    with patch.dict(
        os.environ,
        {
            "WRAPPER_CHANGED": "true",
            "WRAPPER_VERSION": "0.5.0",
            "WRAPPER_RELEASE_RESULT": assets,
            "WRAPPER_MANIFEST_RESULT": manifest,
        },
        clear=True,
    ):
        notice = notifier.wrapper_release_notice("BoundaryML/baml")
    assert "0.5.0 publication did not complete" in notice
    assert f"release assets: {assets}, manifest: {manifest}" in notice
    assert "is available" not in notice
    assert "baml self-update" not in notice
