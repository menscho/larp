"use strict";
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const path = require("node:path");
const server = path.resolve(__dirname, "../editors/vscode/server.js");
const exe = path.resolve(__dirname, process.platform === "win32" ? "../larp.exe" : "../target/release/larp");
const uri = "file:///example.larp";
const doc = { uri, text: "(fn twice ((x i64)) i64 (* x 2))\n(print (twice 3))" };
const input = [
    { id: 1, method: "initialize" },
    { method: "textDocument/didOpen", params: { textDocument: doc } },
    { id: 2, method: "textDocument/completion", params: { textDocument: { uri } } },
    { id: 3, method: "textDocument/definition", params: { textDocument: { uri }, position: { line: 1, character: 9 } } },
    { id: 4, method: "textDocument/hover", params: { textDocument: { uri }, position: { line: 1, character: 2 } } },
    { method: "textDocument/didChange", params: { textDocument: { uri }, contentChanges: [{ text: '(print "\u03bb" oops)' }] } },
    { id: 5, method: "shutdown" }
].map(r => {
    const s = JSON.stringify({ jsonrpc: "2.0", ...r });
    return "Content-Length: " + Buffer.byteLength(s) + "\r\n\r\n" + s;
}).join("");
const p = spawnSync(process.execPath, [server, exe], { input, encoding: "utf8", timeout: 30000 });
assert.equal(p.status, 0, p.stderr);
const results = p.stdout.split(/Content-Length: \d+\r\n\r\n/).slice(1).map(s => JSON.parse(s));
assert.equal(results[1].params.diagnostics.length, 0);
for (const label of ["twice", "json_parse", "print", "lookup", "release", "enable", "swap_at", "trim"]) assert(results[2].result.some(x => x.label === label));
for (const label of ["sqrt", "+!", "sql_get_f64", "json_f64"]) {
    assert(results[2].result.find(x => x.label === label)?.documentation.includes("(" + label + " "), label);
}
assert.equal(results[3].result.range.start.character, 4);
assert.match(results[4].result.contents.value, /print/);
assert.equal(results[5].params.diagnostics[0].range.start.character, 11);
console.log("ok  editor");
