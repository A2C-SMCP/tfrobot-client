// Real stdio MCP fixture: resources are read from a test-owned JSON file on each request.
// Deliberately sends no list_changed notification: explicit refresh must discover changes.
const fs = require('node:fs');
const readline = require('node:readline');
const root = 'skill://fixture/example';
readline.createInterface({ input: process.stdin, terminal: false }).on('line', (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  let result;
  switch (method) {
    case 'initialize':
      result = { protocolVersion: '2025-03-26', serverInfo: { name: 'skills', version: '1' }, capabilities: { resources: {}, tools: {} } };
      break;
    case 'tools/list': result = { tools: [] }; break;
    case 'resources/list': {
      const data = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
      result = { resources: data.present ? [
        { name: 'example', uri: root, mimeType: 'text/markdown', _meta: { source: 'resources' } },
        { name: 'SKILL.md', uri: `${root}/SKILL.md`, mimeType: 'text/markdown' },
      ] : [] };
      break;
    }
    case 'resources/read': {
      const data = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
      result = { contents: [{ uri: params.uri, mimeType: 'text/markdown', text: `---\nname: example\ndescription: Fixture skill\n---\n${data.body}\n` }] };
      break;
    }
    case 'ping': result = {}; break;
    default:
      process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32601, message: 'Method not found' } })}\n`);
      return;
  }
  process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', id, result })}\n`);
});
