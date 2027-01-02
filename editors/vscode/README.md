# Larp

File icon, syntax highlighting, bracket pairing and snippets for `.larp` programs. Type `add`, `chunks`, `lines`, `dict`, `cond`, `sum`, `main`, `fn`, `for`, `for_u64`, `count`, `find_eq`, `map`, `filter`, `sha256`, `window` or `test` to insert a snippet. The selected file icon theme can override language icons. In a trusted workspace, set `larp.compiler` to the path to the Larp executable and reload the extension. It checks files as you type. Save before checking local file imports. Use completion after an opening parenthesis, hover for the signatures from `larp spec`, or Go to Definition for declarations in the current document.

For other editors, launch `node server.js PATH_TO_LARP` and use the Language Server Protocol over stdio. This server accepts full-document updates. It passes text to `larp check - --json`, so local files cannot be imported through it.
