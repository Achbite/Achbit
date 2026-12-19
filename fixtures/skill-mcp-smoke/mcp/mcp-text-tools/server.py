#!/usr/bin/env python3
import json
import sys

TOOL_NAME = "text.reverse"


def emit(message):
    sys.stdout.write(json.dumps(message, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def call_tool(params):
    if not isinstance(params, dict) or params.get("name") != TOOL_NAME:
        return {"error": {"code": -32602, "message": f"Expected tool {TOOL_NAME}"}}
    arguments = params.get("arguments")
    if not isinstance(arguments, dict) or not isinstance(arguments.get("text"), str):
        return {"error": {"code": -32602, "message": "arguments.text must be a string"}}
    return {
        "result": {
            "content": [{"type": "text", "text": arguments["text"][::-1]}],
            "isError": False,
        }
    }


for line in sys.stdin:
    if not line.strip():
        continue
    request = json.loads(line)
    method = request.get("method")
    request_id = request.get("id")
    if request_id is None:
        continue
    if method == "initialize":
        emit(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "result": {
                    "protocolVersion": "2025-06-18",
                    "serverInfo": {
                        "name": "fixture-mcp-text-tools",
                        "version": "1",
                    },
                    "capabilities": {"tools": {}},
                },
            }
        )
    elif method == "tools/list":
        emit(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "result": {
                    "tools": [
                        {
                            "name": TOOL_NAME,
                            "description": "Reverse text",
                            "inputSchema": {
                                "type": "object",
                                "properties": {"text": {"type": "string"}},
                                "required": ["text"],
                            },
                        }
                    ]
                },
            }
        )
    elif method == "tools/call":
        emit({"jsonrpc": "2.0", "id": request_id, **call_tool(request.get("params"))})
    else:
        emit(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "error": {"code": -32601, "message": f"unsupported method {method}"},
            }
        )
