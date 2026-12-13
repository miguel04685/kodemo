# Creating Kodemo plugins

Kodemo plugins add commands to the top menu and folder context menus. Each
plugin consists of a JSON manifest and Bash scripts. This is a script-based
command system, not a VS Code extension host: VS Code extensions cannot be
installed directly, and plugins cannot currently register editor APIs, panels,
settings, keyboard shortcuts, or syntax highlighters.

## 1. Create a plugin folder

Choose one location:

- **For your user:** `~/.local/share/kodemo/plugins/<plugin-folder>/`
- **For one workspace:** `<workspace>/.kodemo/plugins/<plugin-folder>/`

Kodemo looks for `kodemo-plugin.json` directly inside each plugin folder. For
example:

```text
~/.local/share/kodemo/plugins/folder-hello/
├── kodemo-plugin.json
└── hello.sh
```

Use a unique plugin `id` across both locations. Do not rely on a workspace
plugin overriding a user plugin with the same ID.

## 2. Add a manifest

Create `kodemo-plugin.json` in the plugin folder:

```json
{
  "id": "example-folder-hello",
  "name": "Folder Hello",
  "version": "1.0.0",
  "description": "Shows the folder where a plugin command runs.",
  "menu_title": "Folder Hello",
  "commands": [
    {
      "title": "Show folder",
      "script": "hello.sh",
      "args": ["Hello from Kodemo"],
      "group": "Examples",
      "folder_context": true
    }
  ]
}
```

### Manifest fields

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | string, required | Unique identifier for the plugin. |
| `name` | string, required | Name shown in the Extensions sidebar. |
| `version` | string, required | Version shown in the Extensions sidebar. |
| `description` | string, optional | Description shown in the Extensions sidebar; defaults to empty. |
| `menu_title` | string, optional | Creates a top-level menu with this title. Omit it for a plugin with only folder context actions. |
| `commands` | array, optional | Commands supplied by the plugin; defaults to an empty list. |

Each command supports:

| Field | Type | Meaning |
| --- | --- | --- |
| `title` | string, required | Text displayed for the command. |
| `script` | string, required | Path to a Bash script, normally relative to the plugin folder. |
| `args` | array of strings, optional | Arguments passed to the script in order; defaults to `[]`. |
| `group` | string, optional | Places the command in a submenu of the top-level plugin menu. |
| `folder_context` | boolean, optional | Also adds the command to folder right-click menus; defaults to `false`. |

All commands appear in the plugin's top menu if `menu_title` is present.
Ungrouped commands appear directly in that menu; commands with the same `group`
appear together in a submenu. `group` does not affect folder context menus.
Commands with `folder_context: true` also appear when right-clicking a folder
or the workspace name in Explorer. Without `menu_title`, only those folder
context commands are accessible.

Command-level `id` values are not used by the current loader; `title` is the
displayed name. A script path is resolved from the plugin folder, not the
workspace. The loader does not confine scripts to the plugin folder, so use
relative paths to files shipped with your plugin.

## 3. Add a script

Create `hello.sh` beside the manifest:

```bash
#!/usr/bin/env bash
set -euo pipefail

message="${1:?A message argument is required}"
printf 'Folder: %s\n' "$PWD"
printf 'Message: %s\n' "$message"
```

Kodemo invokes the script with Bash, passing each `args` entry as a separate
argument. Arguments are literal strings: the manifest does not expand `$PWD`,
`~`, or other shell expressions. The script runs:

- In the workspace root when launched from the top menu.
- In the clicked folder when launched from its context menu.
- In the workspace root when launched from the workspace name's context menu.

Use `$PWD` for that working folder and `"$1"`, `"$2"`, and so on for manifest
arguments. To find files shipped alongside your script, derive their location
from the script path instead of `$PWD`:

```bash
script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
```

Scripts are executed by `bash`, so they must contain Bash-compatible code; a
shebang for another interpreter does not change this. A Bash script can invoke
other installed programs, such as Python or Cargo. Bash and any such
dependencies must be available on the user's `PATH`. This also applies on
Windows; Kodemo does not supply Bash or translate paths for a particular Bash
distribution. Because Bash reads the script directly, an executable permission
bit is not required.

Standard input is redirected from a null device: do not use interactive `read`
prompts or commands that require terminal input. Standard output and standard error appear together
in the built-in Terminal. Return a nonzero exit code and print a useful error to
stderr when a command fails. Kodemo reports the exit code and refreshes the
Explorer when the process finishes, including after a failure.

## 4. Load and try it

1. Open a workspace in Kodemo. After adding or editing a manifest, restart
   Kodemo or close and reopen the workspace to reload plugins.
2. Check **Extensions** in the sidebar for **Folder Hello**.
3. Choose **Folder Hello → Examples → Show folder** in the top menu. On a
   narrow window, the menu is inside the collapsed menu.
4. Right-click a folder in Explorer and choose **Show folder**. Compare its
   output with the top-menu output in the built-in Terminal.

The sample only prints text; it does not modify the workspace. An open workspace
is required even for a user-installed plugin. Only one Terminal process can
run at a time; wait for the current process to finish before starting a plugin
command.

## Troubleshooting

- **Plugin is missing:** Check the directory layout and exact manifest name,
  validate the JSON, and reopen the workspace or restart Kodemo. Malformed
  manifests are reported to Kodemo's standard error, not the built-in Terminal.
  Launch Kodemo from a system terminal to see those messages.
- **Menu is missing:** Set `menu_title` for a top menu. For a folder context
  entry, set `folder_context` to `true` and right-click a folder or the
  workspace name, not a file.
- **Script not found:** Check the `script` path relative to the plugin folder
  and ensure the file exists.
- **Command will not start:** Open a workspace, check that Bash is on `PATH`,
  and wait for any running Terminal process to finish.
- **Command fails or cannot find a file:** Check its Terminal output and exit
  code. Remember that relative paths in the script refer to the selected working
  folder, not the plugin folder.

## Trust and safety

Plugins are not sandboxed. Scripts run with the Kodemo user's permissions and
can read, modify, or delete files and access the network. A workspace plugin is
loaded from that workspace; review its manifest and scripts before running its
commands. Loading a manifest does not itself run its scripts.

Plugin authors should quote paths and arguments, check dependencies, report
errors, and avoid overwriting existing files without the user's consent. Do not
put passwords, tokens, or other secrets in manifests or scripts.
