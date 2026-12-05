"""Write the MCP bundle (.mcpb) of a release: sumi-mcp.exe plus a manifest.json
that MCP clients such as Claude Desktop install with one click.

Usage: python -I scripts/make_mcpb.py <stage-dir> <version> <out.mcpb>

<stage-dir> is the package folder that scripts/package.ps1 has filled: it must
hold sumi-mcp.exe, LICENSE, THIRD-PARTY-NOTICES.md and THIRD-PARTY-LICENSES.txt.
The tool list in the manifest is read from the program itself (MCP tools/list),
so it cannot drift from what the server offers.

Format: https://github.com/modelcontextprotocol/mcpb/blob/main/MANIFEST.md
(manifest version 0.3). A bundle is a zip with manifest.json at its root.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

MANIFEST_VERSION = "0.3"
REPO = "https://github.com/congyuemao/sumi"
# Files of the stage folder that go into the bundle, and where.
FILES = {
    "sumi-mcp.exe": "server/sumi-mcp.exe",
    "LICENSE": "LICENSE",
    "THIRD-PARTY-NOTICES.md": "THIRD-PARTY-NOTICES.md",
    "THIRD-PARTY-LICENSES.txt": "THIRD-PARTY-LICENSES.txt",
}


def list_tools(exe: Path, version: str) -> list[dict]:
    """Start the server in standalone mode and ask it for its tools."""
    with tempfile.TemporaryDirectory(prefix="mcpb-") as temp:
        env = os.environ.copy()
        env.pop("SUMI_MCP_ATTACH", None)
        # Keep the journal out of the user's real recovery folder.
        env["SUMI_HISTORY_DIR"] = str(Path(temp) / "history")
        proc = subprocess.Popen([str(exe)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, env=env)
        try:
            def send(msg_id, method, params=None):
                msg = {"jsonrpc": "2.0", "method": method}
                if params is not None:
                    msg["params"] = params
                if msg_id is not None:
                    msg["id"] = msg_id
                proc.stdin.write((json.dumps(msg) + "\n").encode())
                proc.stdin.flush()
                if msg_id is None:
                    return None
                while True:
                    line = proc.stdout.readline()
                    if not line:
                        raise SystemExit("sumi-mcp closed stdout: "
                                         + proc.stderr.read().decode(errors="replace"))
                    reply = json.loads(line)
                    if reply.get("id") == msg_id:
                        if "error" in reply:
                            raise SystemExit(f"{method} failed: {reply['error']}")
                        return reply["result"]

            init = send(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                          "clientInfo": {"name": "make_mcpb", "version": "0"}})
            if init["serverInfo"]["version"] != version:
                raise SystemExit(f"sumi-mcp reports version {init['serverInfo']['version']}, "
                                 f"the package is {version}")
            send(None, "notifications/initialized")
            tools = send(2, "tools/list")["tools"]
        finally:
            proc.stdin.close()
            proc.wait(timeout=20)
    return tools


def short(description: str) -> str:
    """The first sentence of a tool description, for the install page."""
    text = " ".join(description.split())
    depth = 0
    for i, ch in enumerate(text):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth = max(depth - 1, 0)
        elif ch in ".;" and depth == 0 and (i + 1 == len(text) or text[i + 1] == " "):
            return text[:i] + "."
    return text


def manifest(version: str, tools: list[dict]) -> dict:
    return {
        "manifest_version": MANIFEST_VERSION,
        "name": "sumi",
        "display_name": "sumi",
        "version": version,
        "description": (f"Paint in sumi, a painting program for Windows: {len(tools)} tools for "
                        "canvases, brush strokes, layers, selections, transforms and files."),
        "long_description": (
            "sumi is a free, open-source painting program for Windows with a SAI 2-style "
            "workflow. This bundle is its MCP server: the AI makes canvases, paints strokes "
            "with sumi's brushes, manages layers, masks, selections and rulers, reads and "
            "writes `.sai2`, PSD and image files, and looks at what it painted.\n\n"
            "**Two ways to paint**\n\n"
            "- *Own canvas* (default): the AI paints on a canvas of its own. No window is "
            "needed; every step is journaled, so the picture survives a crash.\n"
            "- *In the open sumi window*: turn on **Paint in the open sumi window**, start "
            f"`sumi.exe` ([download]({REPO}/releases)) and tick **Others → Allow AI "
            "Connections**. You watch every stroke, and each AI change is one undo step.\n\n"
            "sumi never goes online. In attach mode it talks to the window through a named "
            "pipe that only your Windows account can open."
        ),
        "author": {"name": "Congyue Mao", "url": "https://github.com/congyuemao"},
        "repository": {"type": "git", "url": f"{REPO}.git"},
        "homepage": "https://congyuemao.github.io/sumi/",
        "documentation": f"{REPO}/blob/main/guide/mcp.md",
        "support": f"{REPO}/issues",
        "server": {
            "type": "binary",
            "entry_point": FILES["sumi-mcp.exe"],
            "mcp_config": {
                "command": "${__dirname}/" + FILES["sumi-mcp.exe"],
                "args": [],
                "env": {"SUMI_MCP_ATTACH": "${user_config.attach}"},
            },
        },
        "user_config": {
            "attach": {
                "type": "boolean",
                "title": "Paint in the open sumi window",
                "description": ("Paint on the picture open in a running sumi window, so you can "
                                "watch every stroke. Needs sumi.exe running with Others → Allow "
                                "AI Connections ticked. Off: the AI gets a canvas of its own."),
                "default": False,
                "required": False,
            },
        },
        "tools": [{"name": t["name"], "description": short(t.get("description", ""))}
                  for t in tools],
        # Attach mode adds the window tools (window_state and others).
        "tools_generated": True,
        "keywords": ["painting", "drawing", "art", "canvas", "brush", "layers", "sai2",
                     "psd", "windows"],
        "license": "MIT",
        "compatibility": {"platforms": ["win32"]},
    }


def check(m: dict, names: set[str]) -> None:
    for key in ("manifest_version", "name", "version", "description", "author", "server"):
        if not m.get(key):
            raise SystemExit(f"manifest has no {key}")
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?", m["version"]):
        raise SystemExit(f"version {m['version']!r} is not semver")
    if m["server"]["entry_point"] not in names:
        raise SystemExit("the entry point is not in the bundle")
    tool_names = [t["name"] for t in m["tools"]]
    if len(tool_names) != len(set(tool_names)) or not all(t["description"] for t in m["tools"]):
        raise SystemExit("tool names must be unique and every tool needs a description")


def main() -> None:
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    stage, version, out = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
    if out.exists():
        raise SystemExit(f"{out} already exists; bump the version or move it away first")
    for name in FILES:
        if not (stage / name).is_file():
            raise SystemExit(f"{stage / name} is missing")
    tools = list_tools(stage / "sumi-mcp.exe", version)
    m = manifest(version, tools)
    check(m, set(FILES.values()))
    with zipfile.ZipFile(out, "x", zipfile.ZIP_DEFLATED, compresslevel=9) as bundle:
        bundle.writestr("manifest.json", json.dumps(m, indent=2, ensure_ascii=False) + "\n")
        for name, entry in FILES.items():
            bundle.write(stage / name, entry)
    print(f"wrote {out} ({out.stat().st_size} bytes, {len(tools)} tools)")


if __name__ == "__main__":
    main()
