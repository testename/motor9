export const log = (...args) => process.stderr.write('[MCP] ' + args.join(' ') + '\n');
export const warn = (...args) => process.stderr.write('[MCP WARN] ' + args.join(' ') + '\n');
export const err = (...args) => process.stderr.write('[MCP ERR] ' + args.join(' ') + '\n');
