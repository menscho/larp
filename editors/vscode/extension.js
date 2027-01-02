"use strict";
const vscode = require("vscode");
const { execFile } = require("node:child_process");
const { topics, definitions, word } = require("./server");

exports.activate = context => {
    const compiler = vscode.workspace.getConfiguration("larp").get("compiler", "larp");
    let names;
    try { names = topics(compiler); }
    catch (e) {
        vscode.window.showErrorMessage("Set larp.compiler to the Larp executable. " + e.message);
        return;
    }
    const selector = { language: "larp" };
    const errors = vscode.languages.createDiagnosticCollection("larp");
    const timers = new Map();
    function update(doc) {
        if (doc.languageId !== "larp") return;
        clearTimeout(timers.get(doc));
        timers.set(doc, setTimeout(() => {
            timers.delete(doc);
            const version = doc.version, text = doc.getText();
            const file = doc.uri.scheme === "file" && !doc.isDirty ? doc.uri.fsPath : "-";
            const proc = execFile(compiler, ["check", file, "--json"],
                { windowsHide: true, timeout: 5000, maxBuffer: 8 << 20 }, (err, stdout) => {
                    if (doc.isClosed || doc.version !== version) return;
                    if (!stdout) return errors.delete(doc.uri);
                    const offset = n => doc.positionAt(Buffer.from(text).subarray(0, n).toString().length);
                    const diagnostics = JSON.parse(stdout).diagnostics || [];
                    errors.set(doc.uri, diagnostics.filter(d => !d.file).map(d => {
                        const range = new vscode.Range(offset(d.start), offset(d.end));
                        const problem = new vscode.Diagnostic(range, d.message, vscode.DiagnosticSeverity.Error);
                        problem.code = d.code;
                        return problem;
                    }));
                });
            proc.stdin.on("error", () => {});
            proc.stdin.end(file === "-" ? text : "");
        }, 250));
    }
    context.subscriptions.push(errors,
        vscode.languages.registerCompletionItemProvider(selector, {
            provideCompletionItems(doc) {
                return [...new Set([...names.keys(), ...definitions(doc.getText()).keys()])].map(label => {
                    const item = new vscode.CompletionItem(label, vscode.CompletionItemKind.Function);
                    item.documentation = names.get(label);
                    return item;
                });
            }
        }, "("),
        vscode.languages.registerHoverProvider(selector, {
            provideHover(doc, pos) {
                const help = names.get(word(doc.getText(), pos));
                if (help) return new vscode.Hover(new vscode.MarkdownString().appendText(help));
            }
        }),
        vscode.languages.registerDefinitionProvider(selector, {
            provideDefinition(doc, pos) {
                const range = definitions(doc.getText()).get(word(doc.getText(), pos));
                if (range) return new vscode.Location(doc.uri, new vscode.Position(range.start.line, range.start.character));
            }
        }),
        vscode.workspace.onDidOpenTextDocument(update),
        vscode.workspace.onDidSaveTextDocument(update),
        vscode.workspace.onDidChangeTextDocument(e => update(e.document)),
        vscode.workspace.onDidCloseTextDocument(doc => {
            clearTimeout(timers.get(doc));
            timers.delete(doc);
            errors.delete(doc.uri);
        }),
        { dispose() { for (const timer of timers.values()) clearTimeout(timer); } });
    vscode.workspace.textDocuments.forEach(update);
};
