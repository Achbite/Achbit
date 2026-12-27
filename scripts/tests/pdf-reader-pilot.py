#!/usr/bin/env python3
"""Cross-repository acceptance with two independently built, locally signed PDF readers."""
import argparse
import base64
import functools
import hashlib
import http.server
import json
import os
import select
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

READER = "native:achbit-pdf"
PRODUCT = Path(__file__).resolve().parents[2]


def sign_key(path):
    subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", path], check=True)
    der = subprocess.check_output(["openssl", "pkey", "-in", path, "-pubout", "-outform", "DER"])
    return base64.b64encode(der[-32:]).decode()


class Fixture(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path.endswith(".zip"):
            self.server.started.set()
            deadline = time.monotonic() + 25
            while not self.server.resume.is_set():
                if select.select([self.connection], [], [], .05)[0] and not self.connection.recv(1):
                    self.server.disconnected.set()
                    return
                if time.monotonic() > deadline:
                    return self.send_error(504)
        return super().do_GET()


def run(args, root, server):
    origin = f"http://127.0.0.1:{server.server_port}"
    public = root / "public"
    publisher = root / "publisher"
    public_key = root / "publisher.b64"
    public_key.write_text(sign_key(publisher))
    market = root / "market"
    env = dict(PATH=os.environ["PATH"], HOME=str(root), ACHBIT_USER_ROOT=str(root / "user"),
               NO_PROXY="127.0.0.1", ACHBIT_PILOT_MARKET_URL=origin + "/v2/plugins.json",
               ACHBIT_PILOT_PUBLIC_KEY=sign_key(market), ACHBIT_PILOT_PDF_KEY=public_key.read_text())
    for version, binary in [("1.0.0", args.v1), ("1.0.1", args.v2)]:
        subprocess.run([sys.executable, PRODUCT / "scripts/package-pdf-reader.py", "--key", publisher,
                        "--binary", binary, "--version", version, "--out", public, "--base-url", origin,
                        "--source-commit", "a" * 40], check=True)

    def publish(revision, *more):
        subprocess.run([sys.executable, args.market_repo / "scripts/publish_v2.py", "--key", market,
                        "--publisher-key", public_key, "--out", public, "--revision", str(revision),
                        "--release", *sorted(public.glob("achbit-pdf-*.json")), *more], check=True)

    def invoke(*words, fail=False):
        result = subprocess.run([args.cli, *words], env=env, cwd=root, input="", timeout=45,
                                text=True, capture_output=True)
        assert (result.returncode != 0) == fail, (words, result.returncode, result.stdout, result.stderr)
        return result.stdout

    def plugins(*words, fail=False):
        text = invoke("plugins", *words, fail=fail)
        return json.loads(text) if text.strip() else None

    def plan(*words):
        return plugins(*words, "--plan")["planId"]

    def apply(pid, *options, fail=False):
        op = plugins("apply", pid, "--request-id", pid, *options, fail=fail)
        if not options and not fail:
            assert op["status"] == "succeeded", op
        return op

    def status():
        return plugins("status", READER)["pdf"]

    publish(1)
    index = public / "v2/plugins.json"
    first_index = index.read_bytes()
    zip1, zip2 = sorted(public.glob("*.zip"))
    original = zip1.read_bytes()
    assert original != zip2.read_bytes()
    core = {p: hashlib.sha256(p.read_bytes()).digest() for p in args.cli.parent.glob("achbit*") if p.is_file()}
    server.started = threading.Event()
    server.resume = threading.Event()
    server.disconnected = threading.Event()
    try:
        invoke("start-host")
        assert status()["state"] == "bundled"
        plugins("install", "--market", "achbit-pdf", fail=True)
        plugins("install", "--market", "achbit-pdf", "--version", "9.9.9", "--plan", fail=True)
        assert [item["version"] for item in plugins("search", "pdf")["versions"]] == ["1.0.1", "1.0.0"]
        index.write_bytes(first_index.replace(b"PDF Reader", b"PDF Reader!", 1))
        plugins("search", "pdf", fail=True)
        index.write_bytes(first_index)
        first = plan("install", "--offline", zip1)
        zip1.write_bytes(original[:-5])
        assert apply(first, fail=True)["status"] == "failed"
        assert status()["state"] == "bundled"
        zip1.write_bytes(original)
        print("PASS distinct keys, forged index, noninteractive confirmation, changed archive")

        install = ("install", "--market", "achbit-pdf", "--version", "1.0.0")
        a, b = plan(*install), plan(*install)
        slow = apply(a, "--async")
        assert server.started.wait(12)
        assert apply(a, "--async")["operationId"] == slow["operationId"]
        apply(b, fail=True)
        assert plugins("cancel", slow["operationId"], fail=True)["status"] == "cancelled"
        assert server.disconnected.wait(5), "cancel must close the pending HTTP request"
        stages = root / "user/data/plugins/managed/pdf-objects"
        for _ in range(50):
            if not list(stages.glob("stage-*")):
                break
            time.sleep(.05)
        assert not list(stages.glob("stage-*"))
        server.resume.set()
        assert status()["state"] == "bundled"
        assert plugins("operation", slow["operationId"], fail=True)["status"] == "cancelled"
        apply(plan("disable", READER))
        apply(b, fail=True)
        assert not status()["enabled"]
        print("PASS overlapping clients, cancellation, stale plan, preserved user intent")

        fresh = plan(*install)
        invoke("stop-host")
        time.sleep(0.6)
        job = apply(fresh, "--async")
        for _ in range(60):
            op = plugins("operation", job["operationId"])
            if op["status"] == "succeeded":
                break
            time.sleep(.2)
        assert op["status"] == "succeeded", op
        assert op == apply(fresh)
        assert not status()["enabled"] and status()["version"] == "1.0.0"
        plugins("apply", fresh, "--request-id", "other-id", fail=True)
        assert plugins("cancel", op["operationId"]) == op
        print("PASS restart between preview and confirmation, detached client, replay, late cancel")

        invoke("start-host")
        apply(plan("update", READER, "--market"))
        assert status()["version"] == "1.0.1" and status()["previousVersion"] == "1.0.0"
        plugins("update", READER, "--market", "--version", "1.0.0", "--plan", fail=True)
        apply(plan("rollback", READER))
        assert status()["version"] == "1.0.0"
        apply(plan("remove", READER))
        assert status()["state"] == "removed"
        index.unlink()
        apply(plan("install", "--offline", zip2))
        assert status()["version"] == "1.0.1" and not status()["enabled"]
        print("PASS update, downgrade refusal, rollback, removal, offline import")

        index.write_bytes(first_index)
        publish(2, "--revoke", hashlib.sha256(zip2.read_bytes()).hexdigest())
        plugins("search", "pdf")
        assert status()["state"] == "damaged"
        index.write_bytes(first_index)
        plugins("search", "pdf", fail=True)
        plugins("repair", READER, "--offline", zip2, "--plan", fail=True)
        apply(plan("restore", READER))
        assert status()["state"] == "bundled" and not status()["enabled"]
        assert all(hashlib.sha256(p.read_bytes()).digest() == sha for p, sha in core.items())
        print("PASS revocation, replay refusal, explicit bundled recovery, unchanged core")
    finally:
        server.resume.set()
        invoke("stop-host")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("cli", "market-repo", "v1", "v2"):
        parser.add_argument("--" + name, type=lambda name: Path(name).resolve(strict=True), required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="achbit-pdf-pilot-") as base:
        root = Path(base)
        handler = functools.partial(Fixture, directory=str(root / "public"))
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
