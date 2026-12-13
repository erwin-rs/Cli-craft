"""Minimal local MCP server for the CLI Craft guide. Reads UTF-8 from stdin."""
import json
import sys

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message["method"]
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}},
                  "serverInfo": {"name": "notes", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "count_words", "description": "Count words in text",
                             "inputSchema": {"type": "object", "properties": {
                                 "text": {"type": "string"}}, "required": ["text"]},
                             "annotations": {"readOnlyHint": True}}]}
    elif method == "tools/call" and message["params"]["name"] == "count_words":
        count = len(message["params"]["arguments"]["text"].split())
        result = {"content": [{"type": "text", "text": str(count)}],
                  "structuredContent": {"words": count}}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"],
                          "error": {"code": -32601, "message": "Unknown method"}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
