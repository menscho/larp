"use strict";
// LSP over stdio. The compiler only sees check and spec requests.
const { spawnSync } = require("node:child_process");

function compiler(exe, args, input) {
    const p = spawnSync(exe, args, { input, encoding: "utf8", windowsHide: true,
        maxBuffer: 8 << 20, timeout: 5000 });
    if (p.error) throw p.error;
    return JSON.parse(p.stdout);
}

function position(source, byte) {
    const text = Buffer.from(source).subarray(0, byte).toString();
    return { line: text.split("\n").length - 1, character: text.length - text.lastIndexOf("\n") - 1 };
}

function check(exe, source) {
    const result = compiler(exe, ["check", "-", "--json"], source);
    return (result.diagnostics || []).map(d => ({
        severity: 1, code: d.code, source: "larp", message: d.message,
        range: { start: position(source, d.start), end: position(source, d.end) }
    }));
}

function topics(exe) {
    const spec = compiler(exe, ["spec"], "");
    const names = new Map(Object.entries(spec.forms));
    for (const [module, lines] of Object.entries(spec.modules || {})) {
        if (!Array.isArray(lines)) continue;
        for (const line of lines) {
            const m = /^\(([\w_]+)/.exec(line);
            if (m) names.set(m[1], module + "\n" + line);
        }
    }
    for (const group of Object.values(spec.operators || {})) {
        for (const op of group.names) names.set(op, group.usage.replace("(OP ", "(" + op + " "));
        for (const [op, usage] of Object.entries(group)) {
            if (op !== "names" && op !== "usage") names.set(op, usage);
        }
    }
    return names;
}

function definitions(source) {
    const names = new Map();
    const pattern = /"(?:\\.|[^"\\])*"|;[^\n]*|\((?:fn|test|struct|enum|result)\s+([A-Za-z_]\w*)/g;
    for (const match of source.matchAll(pattern)) {
        if (!match[1]) continue;
        const at = match.index + match[0].length - match[1].length;
        const start = position(source, Buffer.byteLength(source.slice(0, at)));
        const end = { line: start.line, character: start.character + match[1].length };
        names.set(match[1], { start, end });
    }
    return names;
}

function word(source, pos) {
    const line = source.split(/\r?\n/)[pos.line] || "";
    const left = line.slice(0, pos.character).match(/[^\s()";]*$/)[0];
    return left + line.slice(pos.character).match(/^[^\s()";]*/)[0];
}

function serve(exe) {
    const docs = new Map();
    const names = topics(exe);
    let incoming = Buffer.alloc(0), stopped = false;
    function send(body) {
        const data = JSON.stringify({ jsonrpc: "2.0", ...body });
        process.stdout.write("Content-Length: " + Buffer.byteLength(data) + "\r\n\r\n" + data);
    }
    function handle({ id, method, params = {} }) {
        const doc = params.textDocument || {};
        const uri = doc.uri;
        const source = docs.get(uri) || "";
        const reply = result => send({ id, result });
        switch (method) {
        case "initialize":
            return reply({ capabilities: { textDocumentSync: 1, completionProvider: { triggerCharacters: ["("] },
                definitionProvider: true, hoverProvider: true } });
        case "shutdown": stopped = true; return reply(null);
        case "exit": process.exit(stopped ? 0 : 1); break;
        case "textDocument/didClose":
            docs.delete(uri);
            return send({ method: "textDocument/publishDiagnostics", params: { uri, diagnostics: [] } });
        case "textDocument/didOpen":
        case "textDocument/didChange": {
            const text = doc.text ?? params.contentChanges.at(-1).text;
            docs.set(uri, text);
            const diagnostics = check(exe, text);
            return send({ method: "textDocument/publishDiagnostics", params: { uri, version: doc.version, diagnostics } });
        }
        case "textDocument/completion":
            return reply([...new Set([...names.keys(), ...definitions(source).keys()])]
                .map(label => ({ label, kind: 3, documentation: names.get(label) })));
        case "textDocument/definition": {
            const range = definitions(source).get(word(source, params.position));
            return reply(range ? { uri, range } : null);
        }
        case "textDocument/hover": {
            const value = names.get(word(source, params.position));
            return reply(value ? { contents: { kind: "plaintext", value } } : null);
        }
        default:
            if (id !== undefined) send({ id, error: { code: -32601, message: "Unsupported method" } });
        }
    }
    process.stdin.on("data", chunk => {
        incoming = Buffer.concat([incoming, chunk]);
        for (;;) {
            const i = incoming.indexOf("\r\n\r\n");
            if (i < 0) return;
            const size = Number(/content-length:\s*(\d+)/i.exec(incoming.subarray(0, i).toString())?.[1]);
            if (!Number.isSafeInteger(size) || size > 32 << 20) process.exit(1);
            const end = i + 4 + size;
            if (incoming.length < end) return;
            const body = incoming.subarray(i + 4, end);
            incoming = incoming.subarray(end);
            try { handle(JSON.parse(body.toString())); }
            catch (e) { send({ method: "window/logMessage", params: { type: 1, message: e.message } }); }
        }
    });
}
if (require.main === module) serve(process.argv[2] || "larp");
module.exports = { check, topics, definitions, word };
