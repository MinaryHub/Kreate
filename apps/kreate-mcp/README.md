# kreate-mcp

An MCP server that lets Claude, or any other assistant that speaks MCP, work
in the Kreate you have open: read the scene, run scripts, look at the result,
render it, and open, save or export files. Every edit goes through Kreate's
own operators and can be undone in Kreate.

## Build

```
cargo build --release -p kreate -p kreate-mcp
```

This gives `target/release/kreate.exe` and `target/release/kreate-mcp.exe`.

## Connect

Start Kreate first. While it runs, it accepts connections on the loopback
address only. It writes the port and a random token to `bridge.json` in its
settings folder (`%APPDATA%\Kreate` on Windows), and the connector reads them
from there.

**Claude Code**

```
claude mcp add kreate -- C:\path\to\Kreate\target\release\kreate-mcp.exe
```

**Claude Desktop**: add this to `claude_desktop_config.json`, then restart
Claude Desktop:

```json
{
  "mcpServers": {
    "kreate": {
      "command": "C:\\path\\to\\Kreate\\target\\release\\kreate-mcp.exe"
    }
  }
}
```

## Tools

An assistant asks for the scene, reads the guide to the kind of work, runs one
script for a whole step of it, and gets what changed and the pictures in the
same answer. The five it nearly always needs are marked with a star.

**Seeing and doing**

| Tool | What it does |
|---|---|
| `get_scene` * | What is in the document: objects with their sizes, places, materials, modifiers, features, bones, keys; past 120 objects a row for each |
| `get_context` | What the user means by "this" and "here": the mode, the selection, the view, the last step |
| `guide` * | How a kind of work is done, with scripts that run as they stand: `script`, `modelling`, `cad`, `parts`, `drawings`, `architecture`, `building`, `materials`, `lighting`, `sculpting`, `rigging`, `animation`, `posing`, `motion`, `hair`, `robots`, `assets` |
| `list_operators` * | Finds operators by words, in English or Korean, and gives the exact call of each |
| `run_script` * | Runs a script: operator calls, each a step to undo, in a small Python with names, loops, functions, units and questions about the scene. `look` adds pictures, `fix` mends the last script, `dry_run` tries it |
| `capture_viewport` * | Pictures from any side, through a camera, of some objects only, or at several frames |
| `render_image` | A finished, path-traced picture to a file |
| `undo`, `redo`, `get_history` | Steps through the history |
| `timeline` | The clock, what moves, and the sounds |
| `environment` | The studio that lights the preview |

**Measuring and checking**

| Tool | What it does |
|---|---|
| `measure` | Volume, mass, area, bounds, and the distance between two things |
| `check_overlaps` | What runs into what, how deep, and what only touches |
| `get_mesh`, `get_drawing`, `get_sketch` | Vertices and faces; a drawing's lines, constraints and regions |
| `get_sheet` | A drawing sheet as it comes out on paper: its picture, its views and what is written there |
| `analyze_mesh`, `check_proportions`, `compare_silhouette` | Faults of a sculpted mesh; a figure's proportions; its outline against a picture |
| `check_rig` | Bends every bone and says where the skin tears |

**Files and libraries**

| Tool | What it does |
|---|---|
| `search_assets`, `add_asset` | Free models, materials and skies, and the user's own folders |
| `generate_model`, `generate_height_map` | A model or a surface made by AI from words or a picture |
| `generate_motion` | A movement for a person: the body's from words, the face's from a recorded voice |
| `open_file`, `import_file`, `save_file`, `export_file` | Files in every format Kreate reads and writes |

`mhub.info`, `mhub.artifact_export` and `mhub.snapshot` are for MinaryHub
KOrchestra.

If Kreate is not running, every tool but `guide` returns an error that says
so. Start Kreate and call the tool again; the connector reconnects by itself.
