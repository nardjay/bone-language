// Bone VS Code extension: starts `bone lsp` and speaks LSP over stdio.
//
// The only dependency is vscode-languageclient (see package.json); it is
// NOT bundled in this repository, so run `npm install` in this folder
// before launching. Syntax highlighting (the TextMate grammar) works
// without the server; diagnostics/hover/completion/definition/outline
// need a bone binary that includes the language server (v0.3+).

const vscode = require('vscode');

let client;

async function activate(context) {
    let LanguageClient;
    let TransportKind;
    try {
        ({ LanguageClient, TransportKind } = require('vscode-languageclient/node'));
    } catch (err) {
        vscode.window.showErrorMessage(
            'Bone: vscode-languageclient is not installed. Run `npm install` in editors/vscode, then reload the window. Syntax highlighting still works.'
        );
        return;
    }

    const config = vscode.workspace.getConfiguration('bone');
    const serverPath = config.get('serverPath') || 'bone';

    const serverOptions = {
        command: serverPath,
        args: ['lsp'],
        transport: TransportKind.stdio,
    };
    const clientOptions = {
        documentSelector: [{ scheme: 'file', language: 'bone' }],
        synchronize: {
            // The server uses full-document sync; no file watching needed.
            configurationSection: 'bone',
        },
    };

    client = new LanguageClient('bone', 'Bone Language Server', serverOptions, clientOptions);
    context.subscriptions.push(client);
    try {
        await client.start();
    } catch (err) {
        vscode.window.showErrorMessage(
            `Bone: could not start "${serverPath} lsp". Check the bone.serverPath setting and that your bone build includes the language server (v0.3+).`
        );
    }
}

async function deactivate() {
    if (client) {
        await client.stop();
        client = undefined;
    }
}

module.exports = { activate, deactivate };
