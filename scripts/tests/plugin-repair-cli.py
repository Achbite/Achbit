#!/usr/bin/env python3
"""Repair incompatible user plugins through the same CLI a Session uses."""
import http.server
import importlib.util
import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import threading
from contextlib import closing
from urllib.request import urlopen

spec = importlib.util.spec_from_file_location("support", Path(__file__).with_name("support.py"))
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class QuietProvider(fixture.MockProviderHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if self.respond_to_title(body):
            return
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        routes = {tool["function"]["description"]: tool["function"]["name"] for tool in body.get("tools", [])
                  if tool["function"]["description"] in ("CLI collision route", "MCP collision route", "CLI independent route")}
        scouts = [tool["function"]["name"] for tool in body.get("tools", [])
                  if tool["function"]["description"] == "Return this registration ID"]
        turns = [i for i, message in enumerate(body["messages"]) if message["role"] == "user"
                 and "Check the MCP registration" in fixture.message_text(message.get("content"))]
        if scouts and turns and not any(message["role"] == "tool" for message in body["messages"][turns[-1] + 1:]):
            self._send_tool_calls([(f"identity-{len(turns)}-{i}", name, {}) for i, name in enumerate(scouts)])
        elif routes and not any(m["role"] == "tool" for m in body["messages"]):
            assert len(routes) == 3 and len(set(routes.values())) == 3, routes
            self._send_tool_calls([(f"route-{index}", name, {}) for index, name in enumerate(routes.values())])
        else:
            self._send_text("Done")


def check_service_rollback(root, daemon, plugins):
    service = Path(__file__).resolve().parents[2] / "examples/plugins/local-service"
    receipt = plugins("install", service)
    assert receipt["application"]["status"] == "running", receipt
    ident = receipt["plugin"]["registrationId"]
    settings = daemon.config_root / "config/user/local/settings/user-settings.json"
    original = settings.read_bytes()
    obstruction = settings.with_suffix(".json.tmp")
    obstruction.mkdir()
    try:
        def disable():
            return fixture.api_envelope(daemon.base_url, "/api/host/plugins/manage", token=daemon.token,
                                        method="POST", body={"action": "disable", "target": ident})
        rejected = disable()
        assert rejected["error"] == "write_settings_failed" and rejected["message"], rejected
        status, = plugins("status", ident)["plugins"]
        assert status["enabled"] and status["application"]["status"] == "running", status
        with urlopen(status["application"]["baseUrl"], timeout=3) as response:
            assert response.status == 200
        assert settings.read_bytes() == original
        # If the old artifact also broke, keep the original write error and the failed restart.
        (Path(receipt["plugin"]["path"]) / "entry.mjs").unlink()
        both = disable()
        assert both["error"] == rejected["error"] and both["message"].startswith(rejected["message"]), both
        assert "restore" in both["message"] and settings.read_bytes() == original
        failed, = plugins("status", ident)["plugins"]
        assert failed["application"]["status"] == "failed" and failed["enabled"]
    finally:
        obstruction.rmdir()
    plugins("remove", ident)


def check_skill_identity(root, daemon, plugins):
    def api(path, method="GET", body=None):
        return fixture.api_json(daemon.base_url, path, token=daemon.token, method=method, body=body)
    def write_skill(directory, name="twins"):
        directory.mkdir(parents=True)
        (directory / "SKILL.md").write_text(f"---\nname: {name}\ndescription: Select this fixture\n---\n" + directory.name)
        return directory
    a = plugins("install", write_skill(root / "a"))["plugin"]
    b = plugins("install", write_skill(root / "b"))["plugin"]
    assert a["id"] == b["id"] and a["registrationId"] != b["registrationId"]
    plugins("status", a["id"], success=False)
    def catalog():
        return {p["management"]["path"]: p["uri"] for p in api("/api/conversation/plugins")["plugins"]
                if p.get("displayName") == "twins" and p.get("available")}
    ids = catalog()
    assert ids[a["path"]] != ids[b["path"]]
    current = ids[b["path"]]
    legacy = "plugin://" + b["registrationId"].split(":", 1)[1] + "-b-2@skill"
    db_file = daemon.config_root / "data/agent-runtime/session.sqlite3"
    def session():
        return api("/api/conversation/sessions", "POST", {"workspacePaths": [str(root)],
            "recipe": {"tools": {"kernel": ["fs.read", "plugin.search"], "controls": ["plugin.activate"], "plugins": True}}})["sessionId"]
    def turn(sid, index, uri=None):
        body = {"schemaVersion": fixture.COMMAND_VERSION, "type": "message.submit", "commandId": f"command:{index}",
                "sessionId": sid, "text": f"Complete turn {index}."}
        if uri:
            body["pluginSelections"] = [{"selectionId": f"selection:{index}", "label": "twins", "uri": uri}]
        answer = api(f"/api/conversation/sessions/{sid}/commands", "POST", body)
        assert answer.get("status") in ("accepted", "completed"), answer
        def settled():
            with closing(fixture.sqlite_read_only(db_file)) as db:
                rows = [(kind, json.loads(payload)) for kind, payload in db.execute(
                    "SELECT event_type,payload_json FROM session_events WHERE session_id=? ORDER BY sequence", (sid,))]
            if sum(kind == "run.settled" for kind, _ in rows) < index: return None
            ended = [payload for kind, payload in rows if kind == "run.settled"][-1]
            assert ended["outcome"] == "completed", ended
            return {"plugins": [payload["runtimeSnapshot"]["selectedPlugins"]["plugins"]
                                for kind, payload in rows if kind == "run.started"][-1]}
        return fixture.wait_until(settled, 15, "selected Skill did not settle")["plugins"]
    fresh, old = session(), session()
    for sid, uri in ((fresh, current), (old, legacy)):
        chosen, = turn(sid, 1, uri)
        assert chosen["uri"] == uri and Path(chosen["skillEntryPath"]).samefile(b["path"])
    plugins("remove", a["registrationId"])
    assert catalog()[b["path"]] == current
    for sid, uri in ((fresh, current), (old, legacy)):
        inherited, = turn(sid, 2)
        assert inherited["uri"] == uri and Path(inherited["skillEntryPath"]).samefile(b["path"])
    updated = plugins("update", b["registrationId"], root / "b")["plugin"]
    assert updated["path"] != b["path"] and updated["registrationId"] == b["registrationId"]
    assert catalog()[updated["path"]] == current
    inherited, = turn(old, 3)
    assert inherited["uri"] == legacy and Path(inherited["skillEntryPath"]).samefile(updated["path"])
    collection = root / "collection"
    for leaf in ("one", "two"):
        write_skill(collection / leaf)
    api("/api/user-settings", "PATCH", {"patches": {"skills.mounts": json.dumps([{"id": "pack", "path": str(collection)}])}})
    lookalike = plugins("install", write_skill(root / "lookalike", "guidance:pack"))["plugin"]
    assert lookalike["id"] == "guidance:pack" and lookalike["registrationId"] != lookalike["id"]
    mount, = plugins("status", "guidance:pack")["plugins"]
    assert mount["enabled"] and mount["application"]["status"] == "available", mount
    assert len(mount["entries"]) == 2
    children = [p for p in api("/api/conversation/plugins")["plugins"] if p.get("management", {}).get("id") == "pack"]
    assert len(children) == 2 and len({p["uri"] for p in children}) == 2
    assert all(p["available"] and p["management"]["path"] == str(collection) for p in children)
    first = write_skill(collection / "left" / "same")
    old_collection = session()
    retired_uri = "plugin://pack-same-3@skill"
    one, = turn(old_collection, 1, retired_uri)
    assert Path(one["skillEntryPath"]).samefile(first / "SKILL.md")
    write_skill(collection / "right" / "same")
    one, = turn(old_collection, 2)
    assert Path(one["skillEntryPath"]).samefile(first / "SKILL.md")
    ambiguous = session()
    rejected = fixture.api_envelope(daemon.base_url, f"/api/conversation/sessions/{ambiguous}/commands",
        token=daemon.token, method="POST", body={"schemaVersion":fixture.COMMAND_VERSION, "type":"message.submit",
        "commandId":"command:ambiguous", "sessionId":ambiguous, "text":"Read the selected Skill.",
        "pluginSelections":[{"selectionId":"sel:ambiguous", "label":"twins", "uri":retired_uri}]})
    assert "plugin_selection_ambiguous" in json.dumps(rejected) and '"accepted"' not in json.dumps(rejected), rejected
    (first / "SKILL.md").unlink()
    assert turn(old_collection, 3) == [], "a same-named sibling inherited the removed Skill"
    assert plugins("remove", "guidance:pack")["registration"]["status"] == "removed"
    survivor, = plugins("status", lookalike["registrationId"])["plugins"]
    assert survivor["enabled"] and survivor["path"] == lookalike["path"]


def check_tool_routes(root, daemon, plugins, provider_state):
    def api(path, method="GET", body=None):
        return fixture.api_json(daemon.base_url, path, token=daemon.token, method=method, body=body)
    for ident, description in (("demo", "CLI independent route"), ("mcp.demo", "CLI collision route")):
        directory = root / ident
        directory.mkdir()
        (directory / "achbit-tool.json").write_text(json.dumps({"id": ident, "name": "twins", "description": "Fixture",
            "command": sys.executable, "entry": "main.py", "tools": [{"name": "op", "description": description, "inputSchema": {"type": "object"}}]}))
        (directory / "main.py").write_text("import json,sys\nrequest=json.load(sys.stdin)\nprint(json.dumps({'route': " + repr(ident) + ", 'name':request['name']}))")
        plugins("install", directory)
    script = root / "stdio.py"
    script.write_text("""import json, sys
for line in sys.stdin:
    r = json.loads(line)
    if 'id' not in r: continue
    if r['method'] == 'initialize':
        out = {'protocolVersion': '2025-06-18', 'capabilities': {'tools': {}}, 'serverInfo': {'name':'twins', 'version':'1'}}
    elif r['method'] == 'tools/list':
        out = {'tools':[{'name':'op', 'description':'MCP collision route', 'inputSchema':{'type':'object'}}]}
    else:
        out = {'content':[{'type':'text','text':'stdio ' + r['params']['name']}]}
    print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':out}), flush=True)
""")
    servers = [{"id":"demo", "name":"twins", "command":sys.executable, "args":shlex.quote(str(script))},
               {"id":"first-party.github", "name":"twins", "command":sys.executable, "args":shlex.quote(str(script)), "enabled": False}]
    api("/api/user-settings", "PATCH", {"patches": {"mcp.servers":json.dumps(servers), "agent.permissions.external":"allow"}})
    catalog = api("/api/conversation/plugins")["plugins"]
    uris = {"plugin://demo@cli", "plugin://mcp.demo@cli", "plugin://demo@mcp"}
    assert {p["uri"] for p in catalog if p["displayName"] == "twins" and p["available"]} == uris
    assert any(p["uri"] == "plugin://github@first-party" and p["available"] for p in catalog)
    sid = api("/api/conversation/sessions", "POST", {"workspacePaths":[str(root)], "recipe":{"tools":{"kernel":["fs.read"],"controls":[],"plugins":True}}})["sessionId"]
    accepted = api(f"/api/conversation/sessions/{sid}/commands", "POST", {"schemaVersion":fixture.COMMAND_VERSION,
        "type":"message.submit","commandId":"command:routes", "sessionId":sid, "text":"Call each selected route once.",
        "pluginSelections":[{"selectionId":f"sel:{index}", "uri":uri, "label":"twins"} for index,uri in enumerate(sorted(uris))]})
    assert accepted["status"] == "accepted", accepted
    fixture.wait_completed(daemon, provider_state, sid, "colliding routes")
    with closing(fixture.sqlite_read_only(daemon.config_root / "data/agent-runtime/session.sqlite3")) as db:
        records = [json.loads(payload)["record"] for payload, in db.execute(
            "SELECT payload_json FROM session_events WHERE session_id=? AND event_type='tool.completed' ORDER BY sequence", (sid,))]
    outputs = [record["output"] for record in records]
    assert {record["toolName"] for record in records} >= {"demo.op", "mcp.demo.op"} and len(records) == 3, records
    assert {output.get("route") for output in outputs if "route" in output} == {"demo", "mcp.demo"}, outputs
    assert all(output["name"] == "op" for output in outputs if "route" in output)
    assert any("stdio op" in json.dumps(output) for output in outputs)


def check_mcp_spelling(root, daemon):
    def api(path, method="GET", body=None):
        return fixture.api_json(daemon.base_url, path, token=daemon.token, method=method, body=body)
    script = root / "spelling.py"
    script.write_text("""import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    if request['method'] == 'initialize':
        result = {'protocolVersion':'2025-06-18','capabilities':{'tools':{}},'serverInfo':{'name':'Scout','version':'1'}}
    elif request['method'] == 'tools/list':
        result = {'tools':[{'name':'identity','description':'Return this registration ID','inputSchema':{'type':'object'}}]}
    else:
        result = {'content':[{'type':'text','text':sys.argv[1]}]}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
""")
    def register(*ids):
        servers = [{"id": ident, "name":"Scout", "command":sys.executable,
                    "args":shlex.join([str(script), ident])} for ident in ids]
        api("/api/user-settings", "PATCH", {"patches":{"mcp.servers":json.dumps(servers), "agent.permissions.external":"allow"}})
        return {item["management"]["id"]:item["uri"] for item in api("/api/conversation/plugins")["plugins"]
                if item.get("management", {}).get("key") == "mcp.servers"}
    def session():
        return api("/api/conversation/sessions", "POST", {"workspacePaths":[str(root)],
                   "recipe":{"tools":{"kernel":["fs.read"],"controls":[],"plugins":True}}})["sessionId"]
    def turn(sid, seq, uri=None):
        command = {"schemaVersion":fixture.COMMAND_VERSION, "type":"message.submit", "commandId":f"command:spelling-{seq}",
                   "sessionId":sid,"text":f"Check the MCP registration for turn {seq}."}
        if uri:
            command["pluginSelections"] = [{"selectionId":f"sel:{seq}","label":"Scout","uri":uri}]
        assert api(f"/api/conversation/sessions/{sid}/commands", "POST", command)["status"] == "accepted"
        def settled():
            with closing(fixture.sqlite_read_only(daemon.config_root / "data/agent-runtime/session.sqlite3")) as db:
                rows = [(kind, run, json.loads(payload)) for kind,run,payload in db.execute(
                    "SELECT event_type,run_id,payload_json FROM session_events WHERE session_id=? ORDER BY sequence", (sid,))]
            ended = [(run, payload) for kind, run, payload in rows if kind == "run.settled"]
            if len(ended) < seq: return None
            run, finish = ended[-1]
            assert finish["outcome"] == "completed", finish
            snapshot, = [p["runtimeSnapshot"]["selectedPlugins"]["plugins"] for k, r, p in rows if k == "run.started" and r == run]
            outputs = [p["record"]["output"]["content"][0]["text"] for k,r,p in rows if k == "tool.completed" and r == run]
            return {"selected": [p["uri"] for p in snapshot], "owners": [p["capabilityRefs"] for p in snapshot], "called": outputs}
        return fixture.wait_until(settled, 20, "MCP spelling run did not settle")
    upper, lower = session(), session()
    first = register("Scout")["Scout"]
    before = turn(upper, 1, first)
    assert before["called"] == ["Scout"] and before["owners"] == [["mcp-server:Scout"]], before
    together = register("Scout", "scout")
    after = turn(upper, 2)
    assert after["called"] == ["Scout"] and after["owners"] == before["owners"], (before, after)
    assert together == {"Scout":first, "scout":"plugin://scout@mcp"}, together
    assert turn(lower, 1, together["scout"])["called"] == ["scout"]
    assert register("Scout") == {"Scout": first}
    assert turn(upper, 3)["called"] == ["Scout"]
    missing = turn(lower, 2)
    assert missing == {"selected":[], "owners":[], "called":[]}, missing
    assert register("scout") == {"scout": "plugin://scout@mcp"}
    missing = turn(upper, 4)
    assert missing == {"selected":[], "owners":[], "called":[]}, missing


def run():
    with tempfile.TemporaryDirectory(prefix="achbit plugin-repair-") as directory:
        root = Path(directory)
        candidate = root / "theme"
        candidate.mkdir()
        manifest = {"id": "example.custom-theme", "name": "Custom theme", "slots": ["theme"], "entry": "entry.js"}
        manifest_file = candidate / "achbit-ui.json"
        manifest_file.write_text(json.dumps(manifest))
        (candidate / "entry.js").write_text("export default { apply() {} }")
        daemon = fixture.OwnedDaemon(root / "state")

        def plugins(*args, success=True):
            call = subprocess.run(
                [str(fixture.CLI_BINARY), "--api", daemon.base_url, "--no-auto-start-kernel", "plugins", *map(str, args)],
                env={**fixture.shell_environment(daemon), "ACHBIT_USER_ROOT": str(daemon.config_root)},
                capture_output=True, encoding="utf-8", timeout=20,
            )
            receipt = json.loads(call.stdout) if call.stdout.lstrip().startswith("{") else None
            diagnostic = call.stderr or (receipt or {}).get("application", {}).get("error", "")
            fixture.require((call.returncode == 0) == success, f"plugins {args[0]} exited {call.returncode}: {diagnostic}")
            return receipt

        provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), QuietProvider)
        provider.provider_state = fixture.ProviderState(root)
        thread = threading.Thread(target=provider.serve_forever, daemon=True)
        thread.start()
        try:
            fixture.write_configuration(daemon.config_root, f"http://127.0.0.1:{provider.server_port}/v1", {"agent.subagents.enabled": False})
            daemon.start()
            # The preview outlives temporary ZIP extraction and supplies the path the installer consumes.
            archive = Path(__file__).resolve().parents[2] / "examples/plugins/downloads/ui-theme-0.7.84.zip"
            preview = plugins("inspect", archive)
            assert all(Path(preview[field]).samefile(archive) for field in ("manifestPath", "path")), preview
            imported = plugins("install", preview["manifestPath"])
            assert imported["plugin"]["id"] == preview["id"] and imported["plugin"]["kind"] == "ui"
            plugins("remove", imported["plugin"]["path"])

            installed = Path(plugins("install", candidate)["plugin"]["path"])
            plugins("disable", installed)
            # An existing installation can declare a slot the current GUI no longer supports.
            retired = installed / "achbit-ui.json"
            retired.write_text(json.dumps({**manifest, "slots": ["retired.slot"]}))
            failed, = plugins("status", manifest["id"])["plugins"]
            assert failed["application"]["status"] == "failed" and failed["application"]["error"]
            assert failed["path"] == str(installed)

            plugins("install", candidate, success=False)
            manifest_file.write_text(json.dumps({**manifest, "id": "example.unrelated"}))
            plugins("update", installed, candidate, success=False)
            manifest_file.write_text(retired.read_text())
            plugins("update", installed, candidate, success=False)
            unchanged, = plugins("list")["plugins"]
            assert unchanged["path"] == str(installed) and not unchanged["enabled"]

            manifest_file.write_text(json.dumps(manifest))
            plugins("inspect", candidate)
            plugins("update", manifest["id"], candidate)
            repaired, = plugins("status", manifest["id"])["plugins"]
            assert repaired["path"] != str(installed) and not repaired["enabled"]
            assert repaired["slots"] == ["theme"] and not repaired.get("error")
            assert json.loads(retired.read_text())["slots"] == ["retired.slot"]
            # Legacy UI registrations store only their path; a missing ID cannot identify a replacement.
            (Path(repaired["path"]) / "achbit-ui.json").write_text("{")
            unidentified, = plugins("status", repaired["path"])["plugins"]
            assert unidentified["application"]["status"] == "failed"
            plugins("update", repaired["path"], candidate, success=False)

            tool = root / "text-tool"
            tool.mkdir()
            for filename, content in plugins("template", "cli")["content"].items():
                (tool / filename).write_text(content, encoding="utf-8")
            tool_receipt = plugins("install", tool)["plugin"]
            tool_id = tool_receipt["id"]
            old_tool = Path(tool_receipt["path"])
            (old_tool / "achbit-tool.json").write_text("{")
            broken, = plugins("status", tool_id)["plugins"]
            assert broken["path"] == str(old_tool) and broken["application"]["status"] == "failed"
            assert plugins("disable", tool_id)["application"]["status"] == "disabled"
            rejected = plugins("enable", tool_id, success=False)
            assert rejected["application"] == broken["application"]
            assert rejected["application"]["error"] == rejected["plugin"]["error"]
            plugins("update", tool_id, tool)
            working, = plugins("status", tool_id)["plugins"]
            assert working["enabled"] and working["application"]["status"] == "available"
            assert working["path"] != str(old_tool) and not working.get("error")
            check_service_rollback(root, daemon, plugins)
            check_skill_identity(root, daemon, plugins)
            check_tool_routes(root, daemon, plugins, provider.provider_state)
            check_mcp_spelling(root, daemon)
            print("[plugin-repair-cli] PASS: UI/CLI repair, service rollback and original errors, stable and legacy Skill selections, three distinct live tool routes, stable MCP registration spelling")
        finally:
            try:
                daemon.close()
            finally:
                provider.shutdown()
                thread.join()
                provider.server_close()


if __name__ == "__main__":
    run()
