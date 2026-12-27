#!/usr/bin/env python3
"""Exercise both native registrations through packaged debug CLIs and an isolated signed market."""
import argparse
import functools
import hashlib
import http.server
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import threading


SCRIPTS = Path(__file__).resolve().parents[1]
sign_key = runpy.run_path(str(Path(__file__).with_name("pdf-reader-pilot.py")))["sign_key"]
PDF = "native:achbit-pdf"
ARXIV = "native:achbit-arxiv"
V1, V2 = "1.0.0", "1.0.1"


class Market(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path.endswith(".zip"):
            self.server.downloads.append(self.path)
        super().do_GET()


class SetupProvider(http.server.BaseHTTPRequestHandler):
    """A real Session makes tool calls. The fixture only chooses the next request."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        try:
            delta = self.next_step(request)
        except Exception as error:
            self.server.errors.append(repr(error))
            delta = {"content": "Unexpected tool surface"}
        choice = {"index": 0, "delta": delta, "finish_reason": "tool_calls" if "tool_calls" in delta else "stop"}
        body = {"id": "pilot", "object": "chat.completion.chunk", "model": "fixture",
                "created": 1, "choices": [choice]}
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(("data: " + json.dumps(body) + "\n\ndata: [DONE]\n\n").encode())

    def next_step(self, request):
        messages = request["messages"]
        if "Name this conversation" in str(messages[0]["content"]):
            return {"content": "Plugin trial"}
        tools = {tool["function"]["name"] for tool in request["tools"]}
        results = {m["tool_call_id"]: m["content"] for m in messages if m["role"] == "tool"}

        def call(name, **params):
            assert name in tools, tools
            function = {"name": name, "arguments": json.dumps(params)}
            return {"tool_calls": [{"index": 0, "id": name, "type": "function", "function": function}]}

        if "plugin_search" not in results:
            assert "arxiv_read" not in tools and "plugin_install" in tools, tools
            return call("plugin_search", query="arxiv.read")
        if "plugin_install" not in results:
            hit = json.loads(results["plugin_search"])["details"]["setup"]
            assert hit["tool"] == "plugin.install" and hit["registrationId"] == ARXIV, hit
            return call("plugin_install", registrationId=hit["registrationId"])
        receipt = json.loads(results["plugin_install"])
        if receipt.get("status") == "denied":
            return {"content": "Declined"}
        assert receipt["registrationId"] == ARXIV and receipt["version"] == V1, receipt
        assert receipt["uri"] == "plugin://arxiv@first-party", receipt
        assert "plugin_activate" not in results and "arxiv_read" in tools, (tools, results)
        if "arxiv_read" not in results:
            return call("arxiv_read", id="invalid")
        assert "Use an arXiv ID" in results["arxiv_read"], results
        return {"content": "Reader called"}


def agent_setup(cli, root, env, market, archive):
    user = root / "agent"
    env = dict(env, ACHBIT_USER_ROOT=str(user), ACHBIT_LLM_API_KEY="local-fixture")
    settings = user / "config/user/local/settings"
    settings.mkdir(parents=True)
    start = len(market.downloads)

    def command(*words, expected=0):
        result = subprocess.run([cli, *words], cwd=root, env=env, input="", timeout=60,
                                text=True, capture_output=True)
        assert not provider.errors, provider.errors
        assert result.returncode == expected, (result.stdout, result.stderr)
        return result.stdout.strip()

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), SetupProvider) as provider:
        provider.errors = []
        thread = threading.Thread(target=provider.serve_forever, daemon=True)
        thread.start()
        profile = dict(id="local", name="Local", kind="openaiCompatible", providerFlavor="openai",
                       baseUrl=f"http://127.0.0.1:{provider.server_port}/v1", model="fixture",
                       enabled=True, contextWindowTokens=65536, maxOutputTokens=512)
        (settings / "llm-profiles.json").write_text(json.dumps(dict(profiles=[profile], defaultProfileId="local")))
        (settings / "user-settings.json").write_text(json.dumps({"agent.permissions.external": "allow",
                                                                "workbench.language": "en", "gui.autoUpdate": False}))
        try:
            command("start-host")
            for decision, answer in [("2", "Declined"), ("1", "Reader called")]:
                session = json.loads(command("new", "-C", str(root), "--json"))["sessionId"]
                ask = ("ask", "--plain", "--session", session)
                prompt = command(*ask, "Read https://arxiv.org/abs/1706.03762v7", expected=5)
                assert "official-market:" + ARXIV in prompt and len(market.downloads) == start, prompt
                assert command(*ask, "/reply " + decision) == answer
            assert market.downloads[start:] == ["/" + archive.name]
            print("PASS one user approval per attempt, no pre-download, activation and read in the original run")
        finally:
            provider.shutdown()
            thread.join()
            command("stop-host")


def run(args, root, server):
    origin = f"http://127.0.0.1:{server.server_port}"
    public = root / "public"
    publisher = root / "publisher"
    key = root / "publisher.b64"
    key.write_text(sign_key(publisher))
    market = root / "market"
    env = dict(PATH=os.environ["PATH"], HOME=str(root), NO_PROXY="127.0.0.1",
               ACHBIT_USER_ROOT=str(root / "user"), ACHBIT_PILOT_MARKET_URL=origin + "/v2/plugins.json",
               ACHBIT_PILOT_PUBLIC_KEY=sign_key(market), ACHBIT_PILOT_NATIVE_KEY=key.read_text())

    def package(slug, version, binary):
        result = subprocess.check_output([
            sys.executable, SCRIPTS / "package-native.py", "--plugin", slug, "--key", publisher,
            "--binary", binary, "--version", version, "--out", public, "--base-url", origin,
            "--source-commit", ("a" if slug == "pdf" else "b") * 40], text=True)
        return Path(result.strip()).with_suffix(".zip")

    def publish(revision, *revoked):
        subprocess.run([sys.executable, args.market_repo / "scripts/publish_v2.py", "--key", market,
                        "--publisher-key", key, "--out", public, "--revision", str(revision),
                        "--release", *sorted(public.glob("achbit-*.json")),
                        *[arg for archive in revoked for arg in ("--revoke", digest(archive))]], check=True)

    def digest(path):
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def invoke(*words, fail=False, legacy=False):
        environment = env.copy()
        if legacy:
            environment["ACHBIT_USER_ROOT"] = str(root / "old-user")
            environment["ACHBIT_PILOT_PDF_KEY"] = environment.pop("ACHBIT_PILOT_NATIVE_KEY")
        result = subprocess.run([args.legacy_cli if legacy else args.cli, *words], env=environment,
                                cwd=root, input="", timeout=60, text=True, capture_output=True)
        assert (result.returncode != 0) == fail, (words, result.returncode, result.stdout, result.stderr)
        if fail:
            assert result.stderr.strip(), (words, result)
        return result.stdout

    def plugins(*words, **kwargs):
        text = invoke("plugins", *words, **kwargs)
        return json.loads(text) if text.strip() else None

    def status(plugin):
        view = plugins("status", plugin)
        entry = view["plugins"][plugin]
        assert entry["registrationId"] == plugin and view["schemaVersion"] == 2, view
        if plugin == PDF:
            assert view["pdf"] == {k: v for k, v in entry.items() if k != "operation"}
            assert view["operation"] == entry["operation"]
        return entry

    def installed(plugin, version, previous=None, enabled=True):
        row = status(plugin)
        assert (row["state"], row["version"], row["previousVersion"], row["enabled"]) == (
            "installed", version, previous, enabled), row
        return row

    def search(slug, expected, legacy=False):
        result = plugins("search", slug, legacy=legacy)
        assert [v["sha256"] for v in result["versions"]] == [digest(z) for z in expected], result

    def plan(plugin, *words):
        proposal = plugins(*words, "--plan")
        assert proposal["registrationId"] == plugin and proposal["action"] == words[0], proposal
        assert proposal["effect"] == {PDF: "workspaceRead", ARXIV: "networkRead"}[plugin], proposal
        return proposal["planId"]

    def apply(pid):
        receipt = plugins("apply", pid, "--request-id", pid)
        assert receipt["status"] == "succeeded", receipt
        assert receipt == plugins("operation", receipt["operationId"])
        return receipt

    core = {p: digest(p) for p in args.cli.parent.glob("achbit*") if p.is_file()}
    pdf1 = package("pdf", V1, args.pdf_v1)
    pdf2 = package("pdf", V2, args.pdf_v2)
    publish(1)
    index = public / "v2/plugins.json"
    old_index = index.read_bytes()
    arxiv1 = package("arxiv", V1, args.arxiv_v1)
    arxiv2 = package("arxiv", V2, args.arxiv_v2)
    assert len({digest(z) for z in (pdf1, pdf2, arxiv1, arxiv2)}) == 4
    server.downloads = []
    invoke("start-host")
    try:
        search("pdf", [pdf2, pdf1])
        search("arxiv", [])
        tampered = json.loads(old_index)
        tampered["payload"]["plugins"][-1]["tags"][0]["name"] = "Changed"
        index.write_text(json.dumps(tampered, separators=(",", ":"), ensure_ascii=False))
        plugins("search", "--market", fail=True)
        index.write_bytes(old_index)
        first = plugins("search", "--market", "--tag", "reading")
        assert first["total"] == 1 and first["plugins"][0]["id"] == "achbit-pdf", first
        initial = (status(PDF), status(ARXIV))
        plugins("install", "--market", "achbit-arxiv", "--plan", fail=True)
        plugins("install", "--offline", arxiv1, "--plan", fail=True)
        plugins("install", ARXIV, "--offline", pdf1, "--plan", fail=True)
        assert initial == (status(PDF), status(ARXIV))
        apply(plan(PDF, "install", "--offline", pdf1))
        apply(plan(PDF, "disable", PDF))
        saved_pdf = installed(PDF, V1, enabled=False)
        assert not server.downloads
        print("PASS PDF-only catalog, legacy offline syntax, crossed identities rejected, disabled PDF")

        publish(2)
        plugins("search", "--revision", first["revision"], "--offset", "1", fail=True)
        page = plugins("search", "--tag", "reading", "--limit", "1")
        assert page["total"] == 2 and page["nextOffset"] == 1, page
        assert page["plugins"][0]["registrationId"] == PDF and page["plugins"][0]["version"] == V2
        assert {t["id"]: t["count"] for t in page["tags"]}["reading"] == 2
        second = plugins("search", "--tag", "reading", "--offset", "1", "--revision", page["revision"])
        assert second["plugins"][0]["registrationId"] == ARXIV and second["nextOffset"] is None
        article = plugins("search", "--tag", "reading", "--tag", "research", "--kind", "cli", "--query", "科研")
        assert article["total"] == 1 and article["plugins"] == second["plugins"]
        assert plugins("search", "--tag", "unknown")["total"] == 0
        examples = plugins("search", "--tag", "examples")
        assert {p["kind"] for p in examples["plugins"]} == {"ui", "guidance"}
        assert all("registrationId" not in p and "install" not in p for p in examples["plugins"])
        assert not server.downloads and status(ARXIV) == initial[1] and saved_pdf == installed(PDF, V1, enabled=False)
        print("PASS bilingual market tags, versioned paging, no install offers or archive downloads from browsing")
        search("pdf", [pdf2, pdf1])
        search("arxiv", [arxiv2, arxiv1])
        plugins("install", "--market", "achbit-arxiv", fail=True)
        article = plan(ARXIV, "install", "--market", "achbit-arxiv", "--version", V1)
        assert not server.downloads and status(ARXIV) == initial[1]
        apply(article)
        assert server.downloads == ["/" + arxiv1.name]
        assert saved_pdf == installed(PDF, V1, enabled=False)
        installed(ARXIV, V1)
        print("PASS first arXiv download only after confirmation, same version with independent permissions")

        update_pdf = plan(PDF, "update", PDF, "--market")
        update_article = plan(ARXIV, "update", ARXIV, "--market")
        plugins("apply", update_article.split("-", 1)[-1], "--request-id", "wrong-registration", fail=True)
        article_receipt = apply(update_article)
        assert saved_pdf == installed(PDF, V1, enabled=False)
        saved_article = installed(ARXIV, V2, V1)
        pdf_receipt = apply(update_pdf)
        assert pdf_receipt["operationId"] != article_receipt["operationId"]
        assert saved_article == installed(ARXIV, V2, V1)
        installed(PDF, V2, V1, enabled=False)
        assert server.downloads == ["/" + z.name for z in (arxiv1, arxiv2, pdf2)]
        invoke("stop-host")
        invoke("start-host")
        assert apply(update_article) == article_receipt and apply(update_pdf) == pdf_receipt
        apply(plan(PDF, "rollback", PDF))
        installed(PDF, V1, V2, enabled=False)
        assert saved_article == installed(ARXIV, V2, V1)
        apply(plan(ARXIV, "rollback", ARXIV))
        installed(ARXIV, V1, V2)
        installed(PDF, V1, V2, enabled=False)
        assert len(server.downloads) == 3
        print("PASS independent interleaved updates, operation replay across restart, both rollbacks offline")

        apply(plan(PDF, "update", PDF, "--market"))
        apply(plan(ARXIV, "update", ARXIV, "--market"))
        saved_pdf = installed(PDF, V2, V1, enabled=False)
        publish(3, arxiv2)
        assert plugins("search", "--tag", "research")["plugins"][0]["version"] == V1
        search("arxiv", [arxiv1])
        search("pdf", [pdf2, pdf1])
        assert status(ARXIV)["state"] == "damaged"
        assert saved_pdf == installed(PDF, V2, V1, enabled=False)
        plugins("repair", ARXIV, "--offline", arxiv2, "--plan", fail=True)
        apply(plan(ARXIV, "rollback", ARXIV))
        saved_article = installed(ARXIV, V1, V2)
        plugins("rollback", ARXIV, "--plan", fail=True)
        print("PASS arXiv withdrawal, PDF remains unchanged, no rollback into revoked version")
        if args.legacy_cli:
            invoke("start-host", legacy=True)
            try:
                search("pdf", [pdf2, pdf1], legacy=True)
                print("PASS older PDF-only Host reads mixed catalog with arXiv withdrawal")
            finally:
                invoke("stop-host", legacy=True)

        publish(4, arxiv2, pdf2)
        search("pdf", [pdf1])
        search("arxiv", [arxiv1])
        assert status(PDF)["state"] == "damaged"
        assert saved_article == installed(ARXIV, V1, V2)
        current_index = index.read_bytes()
        index.write_bytes(old_index)
        plugins("search", "--tag", "reading", fail=True)
        plugins("search", "pdf", fail=True)
        plugins("search", "arxiv", fail=True)
        assert status(PDF)["state"] == "damaged"
        assert saved_article == installed(ARXIV, V1, V2)
        apply(plan(PDF, "rollback", PDF))
        installed(PDF, V1, V2, enabled=False)
        apply(plan(ARXIV, "remove", ARXIV))
        assert status(ARXIV)["state"] == "removed"
        apply(plan(ARXIV, "install", ARXIV, "--offline", arxiv1))
        installed(ARXIV, V1)
        installed(PDF, V1, V2, enabled=False)
        assert all(digest(path) == original for path, original in core.items())
        print("PASS PDF withdrawal, replay refused, explicit arXiv offline reinstall, unchanged core")
        if args.agent_cli:
            index.write_bytes(current_index)
            agent_setup(args.agent_cli, root, env, server, arxiv1)
    finally:
        invoke("stop-host")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("cli", "market-repo", "pdf-v1", "pdf-v2", "arxiv-v1", "arxiv-v2", "legacy-cli"):
        parser.add_argument("--" + name, type=lambda p: Path(p).resolve(strict=True), required=name != "legacy-cli")
    parser.add_argument("--agent-cli", type=lambda p: Path(p).resolve(strict=True),
                        help="Also exercise the approval card with a Debug CLI built without either reader.")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="achbit-native-pilot-") as directory:
        root = Path(directory)
        handler = functools.partial(Market, directory=str(root / "public"))
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                run(args, root, server)
            finally:
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    main()
