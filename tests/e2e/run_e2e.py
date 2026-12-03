#!/usr/bin/env python3
"""Opaque-box E2E test runner and offline self-test suite for `nuphy-mcp`.

Uses Python >=3.9 standard library ONLY.
Speaks newline-delimited UTF-8 JSON-RPC 2.0 over real stdin/stdout/stderr pipes.
"""

from __future__ import annotations

import argparse
import copy
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple, Union


REPO_ROOT = Path(__file__).resolve().parents[2]
E2E_DIR = Path(__file__).resolve().parent
CASES_DIR = E2E_DIR / "cases"

TIER_FILES: Dict[int, str] = {
    1: "tier1_feature_coverage.json",
    2: "tier2_boundary_corner.json",
    3: "tier3_cross_feature.json",
    4: "tier4_real_world.json",
}

EXPECTED_15_TOOLS = [
    "get_device_state",
    "get_keymap",
    "update_keymap",
    "reset_keymap_layer",
    "get_lighting",
    "set_lighting",
    "set_per_key_rgb",
    "restore_lighting",
    "get_settings",
    "update_settings",
    "list_macros",
    "upsert_macro",
    "delete_macro",
    "list_backups",
    "restore_backup",
]

EXPECTED_9_RESOURCES = [
    "nuphy://device/info",
    "nuphy://keymap/current",
    "nuphy://lighting/current",
    "nuphy://settings/current",
    "nuphy://macros/current",
    "nuphy://reference/keycodes",
    "nuphy://reference/positions",
    "nuphy://reference/effects",
    "nuphy://backups/index",
]

EXPECTED_FEATURE_AREAS = [f"FA-{i:02d}" for i in range(1, 11)]

ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")


class StdoutPurityError(AssertionError):
    """Raised immediately when child stdout emits non-JSON-RPC data."""


class CaseFailure(AssertionError):
    """Raised when a test step or assertion fails."""


class McpTimeoutError(TimeoutError):
    """Raised when a JSON-RPC response does not arrive within timeout."""


# ---------------------------------------------------------------------------
# Path Extraction, Template Substitution, and Backup Directory Helpers
# ---------------------------------------------------------------------------

_TOKEN_RE = re.compile(
    r"""
    \.([A-Za-z_][A-Za-z0-9_-]*)
    | \[(\*|\d+|"[^"]+"|'[^']+')\]
    """,
    re.VERBOSE,
)


def _parse_path_tokens(path: str) -> List[Tuple[str, Any]]:
    """Parse dot/bracket access path like `result.tools[*].name` or `layers["mac.base"].CAPS`."""
    if not path:
        return []
    tokens: List[Tuple[str, Any]] = []
    pos = 0
    n = len(path)
    # Handle leading identifier without leading dot
    m_first = re.match(r"([A-Za-z_$][A-Za-z0-9_-]*)", path)
    if m_first:
        tokens.append(("key", m_first.group(1)))
        pos = m_first.end()
    while pos < n:
        m = _TOKEN_RE.match(path, pos)
        if not m:
            raise ValueError(f"Invalid extraction path syntax at offset {pos}: {path!r}")
        if m.group(1) is not None:
            tokens.append(("key", m.group(1)))
        else:
            bracket = m.group(2)
            if bracket == "*":
                tokens.append(("wildcard", None))
            elif bracket.isdigit():
                tokens.append(("index", int(bracket)))
            else:
                tokens.append(("key", bracket[1:-1]))
        pos = m.end()
    return tokens


_MISSING = object()


def extract_path(root: Any, path: str) -> Any:
    """Resolve `path` against nested dicts/lists; returns `_MISSING` if absent."""
    if path == "":
        return root
    tokens = _parse_path_tokens(path)

    def _walk(cur: Any, idx: int) -> Any:
        if idx == len(tokens):
            return cur
        if cur is _MISSING:
            return _MISSING
        kind, val = tokens[idx]
        if kind == "wildcard":
            if not isinstance(cur, list):
                return _MISSING
            out = []
            for elem in cur:
                sub = _walk(elem, idx + 1)
                if sub is not _MISSING:
                    out.append(sub)
            return out
        if kind == "index":
            if not isinstance(cur, list) or val < 0 or val >= len(cur):
                return _MISSING
            return _walk(cur[val], idx + 1)
        # kind == "key"
        if isinstance(cur, dict) and val in cur:
            return _walk(cur[val], idx + 1)
        return _MISSING

    return _walk(root, 0)


_VAR_EXACT_RE = re.compile(r"^(?:\$\{([A-Za-z0-9_.-]+)\}|\$(baseline\.[A-Za-z0-9_.-]+))$")
_VAR_EMBED_RE = re.compile(r"(?:\$\{([A-Za-z0-9_.-]+)\}|\$(baseline\.[A-Za-z0-9_.-]+))")


def _lookup_var(name: str, vars_ctx: Dict[str, Any]) -> Any:
    if name in vars_ctx:
        return vars_ctx[name]
    if "." in name:
        val = extract_path(vars_ctx, name)
        if val is not _MISSING:
            return val
    raise KeyError(f"Undefined variable reference: {name!r}")


def substitute_vars(obj: Any, vars_ctx: Dict[str, Any]) -> Any:
    """Recursively substitute `${var}` and `$baseline.foo.bar` placeholders."""
    if isinstance(obj, str):
        m_exact = _VAR_EXACT_RE.match(obj)
        if m_exact:
            key = m_exact.group(1) or m_exact.group(2)
            return copy.deepcopy(_lookup_var(key, vars_ctx))

        def _repl(m: re.Match[str]) -> str:
            key = m.group(1) or m.group(2)
            val = _lookup_var(key, vars_ctx)
            if isinstance(val, (dict, list)):
                return json.dumps(val)
            if val is None:
                return "null"
            if isinstance(val, bool):
                return "true" if val else "false"
            return str(val)

        return _VAR_EMBED_RE.sub(_repl, obj)
    if isinstance(obj, list):
        return [substitute_vars(item, vars_ctx) for item in obj]
    if isinstance(obj, dict):
        return {k: substitute_vars(v, vars_ctx) for k, v in obj.items()}
    return obj


def snapshot_backup_dir(backup_dir: Optional[Path]) -> Tuple[int, int, List[str]]:
    """Return `(backup_entry_count, total_non_dir_files, sorted_rel_paths)`."""
    if backup_dir is None or not backup_dir.exists() or not backup_dir.is_dir():
        return (0, 0, [])
    all_files: List[str] = []
    backup_entries = 0
    for root, _, files in os.walk(backup_dir):
        for fname in files:
            full = Path(root) / fname
            rel = str(full.relative_to(backup_dir))
            all_files.append(rel)
            if fname.endswith(".json") and fname != "index.json":
                backup_entries += 1
    all_files.sort()
    return (backup_entries, len(all_files), all_files)


def has_temp_files(backup_dir: Optional[Path]) -> List[str]:
    """Return any leftover temporary/partial files inside `backup_dir`."""
    if backup_dir is None or not backup_dir.exists() or not backup_dir.is_dir():
        return []
    bad: List[str] = []
    for root, _, files in os.walk(backup_dir):
        for fname in files:
            rel_posix = (Path(root) / fname).relative_to(backup_dir).as_posix()
            if rel_posix == "index.lock":
                continue
            lower = fname.lower()
            if (
                lower.endswith((".tmp", ".part", ".swp", ".lock"))
                or lower.startswith(".tmp")
                or ".tmp." in lower
            ):
                bad.append(rel_posix)
    return sorted(bad)


def extract_tool_json(response: Dict[str, Any]) -> Any:
    """Extract JSON payload from either `result.structuredContent` or `result.content[0].text`."""
    result = response.get("result")
    if not isinstance(result, dict):
        return None
    if result.get("structuredContent") is not None:
        return result["structuredContent"]
    content = result.get("content")
    if isinstance(content, list):
        for item in content:
            if isinstance(item, dict) and isinstance(item.get("text"), str):
                text = item["text"].strip()
                if text:
                    try:
                        return json.loads(text)
                    except json.JSONDecodeError:
                        continue
    return None


def extract_tool_text(response: Dict[str, Any]) -> Optional[str]:
    """Extract concatenated text from `result.content` or serialized `structuredContent`."""
    result = response.get("result")
    if not isinstance(result, dict):
        return None
    content = result.get("content")
    if isinstance(content, list) and content:
        parts = [
            item["text"]
            for item in content
            if isinstance(item, dict) and isinstance(item.get("text"), str)
        ]
        if parts:
            return "\n".join(parts)
    if result.get("structuredContent") is not None:
        return json.dumps(result["structuredContent"])
    return None


def extract_resource_json(response: Dict[str, Any]) -> Any:
    """Extract JSON payload from `result.contents[0].text`."""
    result = response.get("result")
    if not isinstance(result, dict):
        return None
    contents = result.get("contents")
    if isinstance(contents, list) and contents:
        first = contents[0]
        if isinstance(first, dict) and isinstance(first.get("text"), str):
            try:
                return json.loads(first["text"])
            except json.JSONDecodeError:
                return None
    return None


def build_response_context(
    response: Optional[Dict[str, Any]],
    backup_before: Tuple[int, int, List[str]],
    backup_after: Tuple[int, int, List[str]],
    backup_dir: Optional[Path],
    stdout_purity_ok: bool,
    stderr_text: str,
    exit_code: Optional[int] = None,
) -> Dict[str, Any]:
    """Build normalized inspection dictionary for AssertionEngine."""
    entry_delta = backup_after[0] - backup_before[0]
    file_delta = backup_after[1] - backup_before[1]
    ctx: Dict[str, Any] = {
        "response": response,
        "result": response.get("result") if isinstance(response, dict) else None,
        "error": response.get("error") if isinstance(response, dict) else None,
        "tool_json": extract_tool_json(response) if isinstance(response, dict) else None,
        "tool_text": extract_tool_text(response) if isinstance(response, dict) else None,
        "resource_json": extract_resource_json(response) if isinstance(response, dict) else None,
        "backup_entry_delta": entry_delta,
        "backup_file_delta": file_delta,
        "backup_dir_files": backup_after[2],
        "backup_dir_temp_files": has_temp_files(backup_dir),
        "stdout_pure": stdout_purity_ok,
        "stderr": stderr_text,
        "exit_code": exit_code,
    }
    return ctx


# ---------------------------------------------------------------------------
# McpStdioClient
# ---------------------------------------------------------------------------


class McpStdioClient:
    """Manages an MCP stdio child process with strict stdout JSON-RPC 2.0 purity."""

    def __init__(
        self,
        cmd: List[str],
        env: Optional[Dict[str, str]] = None,
        cwd: Optional[Path] = None,
        default_timeout: float = 5.0,
        verbose: bool = False,
    ) -> None:
        self.cmd = cmd
        self.default_timeout = default_timeout
        self.verbose = verbose
        merged_env = os.environ.copy()
        if env:
            merged_env.update(env)

        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(cwd) if cwd else None,
            env=merged_env,
            bufsize=0,
        )
        self._lock = threading.Lock()
        self._next_id = 1
        self._responses: Dict[Any, queue.Queue[Dict[str, Any]]] = {}
        self._null_id_queue: queue.Queue[Dict[str, Any]] = queue.Queue()
        self._notifications: List[Dict[str, Any]] = []
        self._purity_error: Optional[StdoutPurityError] = None
        self._stdout_eof = threading.Event()
        self._stderr_lines: List[str] = []
        self._stdin_closed = False

        self._stdout_thread = threading.Thread(target=self._read_stdout_loop, daemon=True)
        self._stderr_thread = threading.Thread(target=self._read_stderr_loop, daemon=True)
        self._stdout_thread.start()
        self._stderr_thread.start()

    @property
    def stdout_purity_ok(self) -> bool:
        return self._purity_error is None

    @property
    def stdout_purity_error(self) -> Optional[StdoutPurityError]:
        return self._purity_error

    @property
    def stderr_text(self) -> str:
        with self._lock:
            return "\n".join(self._stderr_lines)

    def _record_purity_error(self, msg: str) -> None:
        with self._lock:
            if self._purity_error is None:
                self._purity_error = StdoutPurityError(msg)
            # Wake up any pending waiters
            for q in self._responses.values():
                q.put({"_purity_error": msg})
            self._null_id_queue.put({"_purity_error": msg})

    def _read_stdout_loop(self) -> None:
        assert self.proc.stdout is not None
        try:
            while True:
                raw = self.proc.stdout.readline()
                if not raw:
                    break
                if b"\r" in raw:
                    self._record_purity_error(
                        f"Stdout purity violation: CR character in stdout line: {raw!r}"
                    )
                    continue
                try:
                    line = raw.decode("utf-8")
                except UnicodeDecodeError as exc:
                    self._record_purity_error(
                        f"Stdout purity violation: invalid UTF-8 on stdout ({exc}): {raw!r}"
                    )
                    continue
                if not line.endswith("\n"):
                    self._record_purity_error(
                        f"Stdout purity violation: unterminated JSON line on stdout: {line!r}"
                    )
                    continue
                stripped = line[:-1]
                if not stripped or not stripped.strip():
                    self._record_purity_error(
                        "Stdout purity violation: blank line emitted on stdout"
                    )
                    continue
                if ANSI_ESCAPE_RE.search(stripped):
                    self._record_purity_error(
                        f"Stdout purity violation: ANSI escape sequence on stdout: {stripped!r}"
                    )
                    continue
                try:
                    msg = json.loads(stripped)
                except json.JSONDecodeError as exc:
                    self._record_purity_error(
                        f"Stdout purity violation: non-JSON line on stdout ({exc}): {stripped!r}"
                    )
                    continue
                if not isinstance(msg, dict) or msg.get("jsonrpc") != "2.0":
                    self._record_purity_error(
                        f"Stdout purity violation: non-JSON-RPC 2.0 object on stdout: {stripped!r}"
                    )
                    continue

                if self.verbose:
                    print(f"    <- stdout: {stripped}", file=sys.stderr)

                if "id" in msg:
                    msg_id = msg["id"]
                    if msg_id is None:
                        self._null_id_queue.put(msg)
                    else:
                        with self._lock:
                            target_q = self._responses.setdefault(msg_id, queue.Queue())
                        target_q.put(msg)
                elif "error" in msg:
                    self._null_id_queue.put(msg)
                else:
                    with self._lock:
                        self._notifications.append(msg)
        finally:
            self._stdout_eof.set()
            # Notify any pending waiters on unexpected EOF
            with self._lock:
                for q in self._responses.values():
                    q.put({"_eof": True})
                self._null_id_queue.put({"_eof": True})

    def _read_stderr_loop(self) -> None:
        assert self.proc.stderr is not None
        while True:
            raw = self.proc.stderr.readline()
            if not raw:
                break
            text = raw.decode("utf-8", errors="replace").rstrip("\r\n")
            with self._lock:
                self._stderr_lines.append(text)
            if self.verbose:
                print(f"    [stderr] {text}", file=sys.stderr)

    def check_purity(self) -> None:
        if self._purity_error is not None:
            raise self._purity_error

    def _alloc_id(self) -> int:
        with self._lock:
            req_id = self._next_id
            self._next_id += 1
            self._responses.setdefault(req_id, queue.Queue())
            return req_id

    def _write_line(self, line: str) -> None:
        assert self.proc.stdin is not None
        if self._stdin_closed:
            raise RuntimeError("Cannot write after stdin was closed")
        if self.verbose:
            print(f"    -> stdin:  {line}", file=sys.stderr)
        payload = (line + "\n").encode("utf-8")
        self.proc.stdin.write(payload)
        self.proc.stdin.flush()

    def send_notification(self, method: str, params: Optional[Dict[str, Any]] = None) -> None:
        self.check_purity()
        obj: Dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            obj["params"] = params
        self._write_line(json.dumps(obj, separators=(",", ":")))

    def request(
        self,
        method: str,
        params: Optional[Dict[str, Any]] = None,
        timeout: Optional[float] = None,
    ) -> Dict[str, Any]:
        self.check_purity()
        req_id = self._alloc_id()
        obj: Dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            obj["params"] = params
        self._write_line(json.dumps(obj, separators=(",", ":")))
        return self._wait_response(req_id, timeout or self.default_timeout, method=method)

    def send_pipelined(
        self,
        requests: List[Tuple[str, Optional[Dict[str, Any]]]],
        timeout: Optional[float] = None,
    ) -> List[Dict[str, Any]]:
        self.check_purity()
        req_ids: List[int] = []
        lines: List[str] = []
        for method, params in requests:
            req_id = self._alloc_id()
            req_ids.append(req_id)
            obj: Dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
            if params is not None:
                obj["params"] = params
            lines.append(json.dumps(obj, separators=(",", ":")))
        assert self.proc.stdin is not None
        if self._stdin_closed:
            raise RuntimeError("Cannot write after stdin was closed")
        for line in lines:
            if self.verbose:
                print(f"    -> stdin(pipe): {line}", file=sys.stderr)
        blob = ("\n".join(lines) + "\n").encode("utf-8")
        self.proc.stdin.write(blob)
        self.proc.stdin.flush()

        t = timeout or self.default_timeout
        out: List[Dict[str, Any]] = []
        for req_id, (method, _) in zip(req_ids, requests):
            out.append(self._wait_response(req_id, t, method=method))
        return out

    def send_raw_line(
        self,
        raw_line: str,
        expect_response: bool = True,
        timeout: Optional[float] = None,
    ) -> Optional[Dict[str, Any]]:
        self.check_purity()
        self._write_line(raw_line)
        if not expect_response:
            time.sleep(0.05)
            self.check_purity()
            try:
                unexpected = self._null_id_queue.get_nowait()
            except queue.Empty:
                return None
            if unexpected.get("_eof"):
                return None
            return unexpected
        t = timeout or self.default_timeout
        try:
            msg = self._null_id_queue.get(timeout=t)
        except queue.Empty:
            self.check_purity()
            return None
        self.check_purity()
        if msg.get("_eof"):
            return None
        return msg

    def _wait_response(self, req_id: int, timeout: float, method: str = "") -> Dict[str, Any]:
        with self._lock:
            q = self._responses[req_id]
        try:
            msg = q.get(timeout=timeout)
        except queue.Empty as exc:
            self.check_purity()
            raise McpTimeoutError(
                f"Timed out after {timeout}s waiting for response id={req_id} ({method}). "
                f"stderr:\n{self.stderr_text}"
            ) from exc
        finally:
            with self._lock:
                self._responses.pop(req_id, None)

        self.check_purity()
        if "_purity_error" in msg:
            raise StdoutPurityError(msg["_purity_error"])
        if msg.get("_eof"):
            raise CaseFailure(
                f"Server closed stdout before replying to id={req_id} ({method}). "
                f"rc={self.proc.poll()}, stderr:\n{self.stderr_text}"
            )
        return msg

    def initialize(self, timeout: Optional[float] = None) -> Dict[str, Any]:
        resp = self.request(
            "initialize",
            {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "nuphy-e2e", "version": "1.0.0"},
            },
            timeout=timeout,
        )
        if "error" in resp:
            raise CaseFailure(f"initialize failed: {resp['error']}")
        self.send_notification("notifications/initialized")
        return resp

    def close_and_wait(self, timeout: float = 5.0) -> int:
        if not self._stdin_closed and self.proc.stdin is not None:
            try:
                self.proc.stdin.close()
            except BrokenPipeError:
                pass
            self._stdin_closed = True
        try:
            rc = self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=2.0)
            raise CaseFailure(f"Server did not exit within {timeout}s after stdin EOF")
        self._stdout_thread.join(timeout=2.0)
        self._stderr_thread.join(timeout=2.0)
        self.check_purity()
        return rc

    def terminate(self) -> None:
        if self.proc.poll() is None:
            try:
                if not self._stdin_closed and self.proc.stdin is not None:
                    self.proc.stdin.close()
                    self._stdin_closed = True
            except OSError:
                pass
            try:
                self.proc.wait(timeout=1.5)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=1.5)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait(timeout=1.0)
        self._stdout_thread.join(timeout=1.0)
        self._stderr_thread.join(timeout=1.0)


# ---------------------------------------------------------------------------
# AssertionEngine & Condition Evaluator
# ---------------------------------------------------------------------------


def _type_name(val: Any) -> str:
    if val is None:
        return "null"
    if isinstance(val, bool):
        return "bool"
    if isinstance(val, int):
        return "int"
    if isinstance(val, float):
        return "float"
    if isinstance(val, str):
        return "string"
    if isinstance(val, list):
        return "list"
    if isinstance(val, dict):
        return "dict"
    return type(val).__name__


def _matches_type(val: Any, expected: str) -> bool:
    norm = expected.lower()
    if norm in ("null", "none"):
        return val is None
    if norm in ("bool", "boolean"):
        return isinstance(val, bool)
    if norm in ("int", "integer"):
        return isinstance(val, int) and not isinstance(val, bool)
    if norm in ("float", "number"):
        return isinstance(val, (int, float)) and not isinstance(val, bool)
    if norm in ("str", "string"):
        return isinstance(val, str)
    if norm in ("list", "array"):
        return isinstance(val, list)
    if norm in ("dict", "object"):
        return isinstance(val, dict)
    raise ValueError(f"Unknown type_is value: {expected!r}")


def _is_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool)


def evaluate_when(
    when_spec: Any,
    vars_ctx: Dict[str, Any],
    live: bool,
    step_ctx: Optional[Dict[str, Any]] = None,
) -> bool:
    """Evaluate a `when` conditional dict or list of conditions."""
    if when_spec is None:
        return True
    if isinstance(when_spec, list):
        return all(evaluate_when(item, vars_ctx, live, step_ctx) for item in when_spec)
    if not isinstance(when_spec, dict):
        raise ValueError(f"Invalid when condition: {when_spec!r}")

    if "mode" in when_spec:
        expected_mode = when_spec["mode"]
        actual_mode = "live" if live else "mock"
        if actual_mode != expected_mode:
            return False

    if "path" in when_spec:
        raw_path = when_spec["path"]
        if raw_path.startswith("$"):
            # Resolve against vars_ctx (e.g. $baseline.device.capabilities.per_key_rgb)
            actual = extract_path(vars_ctx, raw_path.lstrip("$"))
        elif step_ctx is not None:
            actual = extract_path(step_ctx, raw_path)
            if actual is _MISSING:
                actual = extract_path(vars_ctx, raw_path)
        else:
            actual = extract_path(vars_ctx, raw_path)

        if "equals" in when_spec:
            exp = substitute_vars(when_spec["equals"], vars_ctx)
            if actual is _MISSING or actual != exp:
                return False
        if "not_equals" in when_spec:
            exp = substitute_vars(when_spec["not_equals"], vars_ctx)
            if actual is _MISSING or actual == exp:
                return False
        if "exists" in when_spec:
            should_exist = bool(when_spec["exists"])
            if (actual is not _MISSING) != should_exist:
                return False
        if "type_is" in when_spec:
            if actual is _MISSING or not _matches_type(actual, when_spec["type_is"]):
                return False

    return True


SUPPORTED_OPERATORS = {
    "equals",
    "not_equals",
    "contains",
    "contains_all",
    "type_is",
    "regex",
    "len_eq",
    "len_gte",
    "in_range",
    "gt",
    "gte",
    "lt",
    "lte",
    "backup_count_delta",
    "expect_error",
    "tool_is_error",
    "jsonrpc_error_code_in",
    "no_temp_files_in_backup_dir",
    "stdout_pure",
    "exit_code",
    "any_of",
}


class AssertionEngine:
    """Evaluates declarative assertions against normalized response/step context."""

    @classmethod
    def check_all(
        cls,
        assertions: List[Dict[str, Any]],
        ctx: Dict[str, Any],
        vars_ctx: Dict[str, Any],
        live: bool,
        step_label: str = "",
    ) -> None:
        for idx, raw_rule in enumerate(assertions):
            if "when" in raw_rule and not evaluate_when(raw_rule["when"], vars_ctx, live, ctx):
                continue
            cls.check_one(raw_rule, ctx, vars_ctx, live, label=f"{step_label}[#{idx}]")

    @classmethod
    def check_one(
        cls,
        raw_rule: Dict[str, Any],
        ctx: Dict[str, Any],
        vars_ctx: Dict[str, Any],
        live: bool,
        label: str = "",
    ) -> None:
        rule = {
            k: (v if k in ("when", "any_of") else substitute_vars(v, vars_ctx))
            for k, v in raw_rule.items()
        }

        if "any_of" in rule:
            branches = rule["any_of"]
            if not isinstance(branches, list) or not branches:
                raise ValueError(f"{label}: any_of must be a non-empty list")
            errors: List[str] = []
            for branch in branches:
                try:
                    if isinstance(branch, list):
                        cls.check_all(branch, ctx, vars_ctx, live, step_label=label)
                    else:
                        cls.check_one(branch, ctx, vars_ctx, live, label=label)
                    return
                except CaseFailure as exc:
                    errors.append(str(exc))
            raise CaseFailure(f"{label}: none of any_of branches matched: {errors}")

        # Standalone whole-step assertions (no `path` required)
        if "backup_count_delta" in rule:
            expected_delta = rule["backup_count_delta"]
            entry_delta = ctx["backup_entry_delta"]
            file_delta = ctx["backup_file_delta"]
            if expected_delta == 0:
                if entry_delta != 0 or file_delta != 0:
                    raise CaseFailure(
                        f"{label}: expected backup_count_delta == 0, got "
                        f"entry_delta={entry_delta}, file_delta={file_delta} "
                        f"(files={ctx['backup_dir_files']})"
                    )
            else:
                if entry_delta != expected_delta or file_delta < expected_delta:
                    raise CaseFailure(
                        f"{label}: expected backup_count_delta == {expected_delta}, got "
                        f"entry_delta={entry_delta}, file_delta={file_delta}"
                    )
            return

        if "no_temp_files_in_backup_dir" in rule:
            expected = bool(rule["no_temp_files_in_backup_dir"])
            temps = ctx["backup_dir_temp_files"]
            if expected and temps:
                raise CaseFailure(f"{label}: found temporary files in backup_dir: {temps}")
            if not expected and not temps:
                raise CaseFailure(f"{label}: expected temporary files in backup_dir, found none")
            return

        if "stdout_pure" in rule:
            expected = bool(rule["stdout_pure"])
            if ctx["stdout_pure"] != expected:
                raise CaseFailure(
                    f"{label}: expected stdout_pure={expected}, got {ctx['stdout_pure']}"
                )
            return

        if "exit_code" in rule:
            exp_rc = rule["exit_code"]
            actual_rc = ctx.get("exit_code")
            if isinstance(exp_rc, list):
                if actual_rc not in exp_rc:
                    raise CaseFailure(
                        f"{label}: expected exit_code in {exp_rc}, got {actual_rc}"
                    )
            elif actual_rc != exp_rc:
                raise CaseFailure(f"{label}: expected exit_code == {exp_rc}, got {actual_rc}")
            return

        if "expect_error" in rule:
            exp_err = bool(rule["expect_error"])
            resp = ctx.get("response") or {}
            has_jsonrpc_err = isinstance(resp, dict) and "error" in resp and resp["error"] is not None
            res = resp.get("result") if isinstance(resp, dict) else None
            has_tool_err = isinstance(res, dict) and bool(res.get("isError", False))
            is_err = has_jsonrpc_err or has_tool_err
            if is_err != exp_err:
                raise CaseFailure(
                    f"{label}: expected expect_error={exp_err}, got is_err={is_err} "
                    f"(response={resp!r})"
                )
            return

        if "tool_is_error" in rule:
            exp = bool(rule["tool_is_error"])
            res = ctx.get("result")
            if not isinstance(res, dict):
                raise CaseFailure(
                    f"{label}: tool_is_error={exp} requires JSON-RPC result, got {ctx.get('response')!r}"
                )
            actual_err = bool(res.get("isError", False))
            if actual_err != exp:
                raise CaseFailure(
                    f"{label}: expected tool_is_error={exp}, got {actual_err} (result={res!r})"
                )
            return

        if "jsonrpc_error_code_in" in rule:
            codes = rule["jsonrpc_error_code_in"]
            err = ctx.get("error")
            if not isinstance(err, dict) or err.get("code") not in codes:
                raise CaseFailure(
                    f"{label}: expected JSON-RPC error code in {codes}, got {err!r}"
                )
            return

        # Path-targeted operators
        if "path" not in rule:
            raise ValueError(f"{label}: assertion missing 'path' or standalone operator: {rule!r}")
        path = rule["path"]
        actual = extract_path(ctx, path)
        if actual is _MISSING:
            raise CaseFailure(f"{label}: path {path!r} not found in context")

        if "equals" in rule:
            if actual != rule["equals"]:
                raise CaseFailure(
                    f"{label}: path {path!r} expected == {rule['equals']!r}, got {actual!r}"
                )
        if "not_equals" in rule:
            if actual == rule["not_equals"]:
                raise CaseFailure(
                    f"{label}: path {path!r} expected != {rule['not_equals']!r}, got {actual!r}"
                )
        if "type_is" in rule:
            if not _matches_type(actual, rule["type_is"]):
                raise CaseFailure(
                    f"{label}: path {path!r} expected type {rule['type_is']!r}, "
                    f"got {_type_name(actual)} ({actual!r})"
                )
        if "contains" in rule:
            needle = rule["contains"]
            if isinstance(actual, str):
                if str(needle) not in actual:
                    raise CaseFailure(
                        f"{label}: path {path!r} string {actual!r} does not contain {needle!r}"
                    )
            elif isinstance(actual, list):
                if needle not in actual:
                    raise CaseFailure(
                        f"{label}: path {path!r} list {actual!r} does not contain {needle!r}"
                    )
            elif isinstance(actual, dict):
                if isinstance(needle, dict):
                    for k, v in needle.items():
                        if k not in actual or actual[k] != v:
                            raise CaseFailure(
                                f"{label}: path {path!r} dict missing {k}={v!r}: {actual!r}"
                            )
                elif needle not in actual:
                    raise CaseFailure(
                        f"{label}: path {path!r} dict missing key {needle!r}: {list(actual.keys())}"
                    )
            else:
                raise CaseFailure(
                    f"{label}: path {path!r} contains requires str/list/dict, got {_type_name(actual)}"
                )
        if "contains_all" in rule:
            needles = rule["contains_all"]
            if not isinstance(needles, list):
                raise ValueError(f"{label}: contains_all requires list")
            for n in needles:
                if isinstance(actual, str):
                    ok = str(n) in actual
                elif isinstance(actual, (list, dict)):
                    ok = n in actual
                else:
                    ok = False
                if not ok:
                    raise CaseFailure(
                        f"{label}: path {path!r} missing required element {n!r} in {actual!r}"
                    )
        if "regex" in rule:
            pattern = rule["regex"]
            if not isinstance(actual, str) or re.search(pattern, actual) is None:
                raise CaseFailure(
                    f"{label}: path {path!r} value {actual!r} did not match regex {pattern!r}"
                )
        if "len_eq" in rule:
            exp_len = rule["len_eq"]
            if not hasattr(actual, "__len__") or len(actual) != exp_len:
                got = len(actual) if hasattr(actual, "__len__") else _type_name(actual)
                raise CaseFailure(f"{label}: path {path!r} expected len == {exp_len}, got {got}")
        if "len_gte" in rule:
            exp_len = rule["len_gte"]
            if not hasattr(actual, "__len__") or len(actual) < exp_len:
                got = len(actual) if hasattr(actual, "__len__") else _type_name(actual)
                raise CaseFailure(f"{label}: path {path!r} expected len >= {exp_len}, got {got}")
        if "in_range" in rule:
            bounds = rule["in_range"]
            if (
                not isinstance(bounds, list)
                or len(bounds) != 2
                or not _is_number(actual)
                or not (bounds[0] <= actual <= bounds[1])
            ):
                raise CaseFailure(
                    f"{label}: path {path!r} value {actual!r} not in range {bounds!r}"
                )
        for op_name, fn in (
            ("gt", lambda a, b: a > b),
            ("gte", lambda a, b: a >= b),
            ("lt", lambda a, b: a < b),
            ("lte", lambda a, b: a <= b),
        ):
            if op_name in rule:
                bound = rule[op_name]
                if not _is_number(actual) or not _is_number(bound) or not fn(actual, bound):
                    raise CaseFailure(
                        f"{label}: path {path!r} expected {op_name} {bound!r}, got {actual!r}"
                    )


# ---------------------------------------------------------------------------
# CaseRunner
# ---------------------------------------------------------------------------


def _apply_save(
    save_spec: Optional[Dict[str, str]],
    ctx: Dict[str, Any],
    vars_ctx: Dict[str, Any],
    target_subdict: Optional[str] = None,
) -> None:
    if not save_spec:
        return
    dest = vars_ctx
    if target_subdict is not None:
        dest = vars_ctx.setdefault(target_subdict, {})
    for var_name, path in save_spec.items():
        val = extract_path(ctx, path)
        if val is _MISSING:
            raise CaseFailure(f"save directive failed: path {path!r} missing for var {var_name!r}")
        dest[var_name] = copy.deepcopy(val)


def _perform_setup(
    setup_items: List[Dict[str, Any]],
    backup_dir: Optional[Path],
    case_tmp_dir: Path,
    vars_ctx: Dict[str, Any],
) -> None:
    for item in setup_items:
        op = item.get("op")
        if op == "write_file":
            base = backup_dir if item.get("root", "backup_dir") == "backup_dir" else case_tmp_dir
            if base is None:
                raise RuntimeError("write_file setup requires valid base directory")
            base.mkdir(parents=True, exist_ok=True)
            rel_path = substitute_vars(item["path"], vars_ctx)
            target = (base / rel_path).resolve()
            if not str(target).startswith(str(base.resolve())):
                raise RuntimeError(f"Setup path escapes directory: {target}")
            target.parent.mkdir(parents=True, exist_ok=True)
            content = substitute_vars(item["content"], vars_ctx)
            if isinstance(content, (dict, list)):
                target.write_text(json.dumps(content, indent=2), encoding="utf-8")
            else:
                target.write_text(str(content), encoding="utf-8")
        elif op == "write_bytes":
            base = backup_dir if item.get("root", "backup_dir") == "backup_dir" else case_tmp_dir
            if base is None:
                raise RuntimeError("write_bytes setup requires valid base directory")
            base.mkdir(parents=True, exist_ok=True)
            rel_path = substitute_vars(item["path"], vars_ctx)
            target = (base / rel_path).resolve()
            if not str(target).startswith(str(base.resolve())):
                raise RuntimeError(f"Setup path escapes directory: {target}")
            target.parent.mkdir(parents=True, exist_ok=True)
            if "bytes" in item and "hex" in item:
                raise ValueError("write_bytes setup cannot specify both 'bytes' and 'hex'")
            if "bytes" in item:
                raw_list = substitute_vars(item["bytes"], vars_ctx)
                if not isinstance(raw_list, list) or not all(
                    isinstance(b, int) and not isinstance(b, bool) and 0 <= b <= 255
                    for b in raw_list
                ):
                    raise ValueError("write_bytes 'bytes' must be a list of integers in 0..=255")
                target.write_bytes(bytes(raw_list))
            elif "hex" in item:
                hex_str = str(substitute_vars(item["hex"], vars_ctx)).replace(" ", "")
                target.write_bytes(bytes.fromhex(hex_str))
            else:
                raise ValueError("write_bytes setup requires 'bytes' or 'hex'")
        elif op == "create_regular_file":
            if backup_dir is None:
                raise RuntimeError("create_regular_file requires backup_dir path")
            backup_dir.parent.mkdir(parents=True, exist_ok=True)
            backup_dir.write_text(str(item.get("content", "sentinel-file")), encoding="utf-8")
        else:
            raise ValueError(f"Unknown setup op: {op!r}")


def _corrupt_latest_backup(backup_dir: Optional[Path]) -> None:
    if backup_dir is None or not backup_dir.exists():
        raise CaseFailure("Cannot corrupt backup: backup_dir does not exist")
    candidates = [
        p
        for p in sorted(backup_dir.rglob("*.json"))
        if p.name != "index.json"
    ]
    if not candidates:
        raise CaseFailure(f"No backup .json file found to corrupt in {backup_dir}")
    target = candidates[-1]
    target.write_text("{corrupt-json-truncated", encoding="utf-8")


class CaseRunner:
    """Executes Tier 1-4 declarative JSON cases against a compiled `nuphy-mcp` binary."""

    def __init__(
        self,
        binary: Optional[Path],
        live: bool = False,
        base_backup_dir: Optional[Path] = None,
        verbose: bool = False,
    ) -> None:
        self.binary = binary
        self.live = live
        self.base_backup_dir = base_backup_dir
        self.verbose = verbose

    def _prepare_case_dirs(
        self, case_id: str, backup_dir_mode: str
    ) -> Tuple[Path, Optional[Path], Optional[tempfile.TemporaryDirectory[str]]]:
        tmp_obj: Optional[tempfile.TemporaryDirectory[str]] = None
        if self.base_backup_dir is not None:
            case_root = (self.base_backup_dir / case_id).resolve()
            if case_root.exists():
                shutil.rmtree(case_root)
            case_root.mkdir(parents=True, exist_ok=True)
        else:
            tmp_obj = tempfile.TemporaryDirectory(prefix=f"nuphy_e2e_{case_id}_")
            case_root = Path(tmp_obj.name).resolve()

        case_tmp_dir = case_root / "tmp"
        case_tmp_dir.mkdir(parents=True, exist_ok=True)

        if backup_dir_mode == "isolated":
            bdir: Optional[Path] = case_root / "backups"
            bdir.mkdir(parents=True, exist_ok=True)
        elif backup_dir_mode == "omit":
            bdir = case_root / "env_backups"
            bdir.mkdir(parents=True, exist_ok=True)
        elif backup_dir_mode == "file":
            bdir = case_root / "backup_sentinel_file"
        elif backup_dir_mode == "nested":
            bdir = case_root / "nested" / "a" / "b" / "c"
        else:
            raise ValueError(f"Unknown backup_dir_mode: {backup_dir_mode!r}")

        return case_tmp_dir, bdir, tmp_obj

    def run_case(self, case: Dict[str, Any]) -> Tuple[str, str]:
        """Run one test case. Returns `(status, detail)` where status in `{PASS, SKIP, FAIL}`."""
        case_id = case["id"]
        modes = case.get("modes", ["mock"])
        current_mode = "live" if self.live else "mock"
        if current_mode not in modes:
            return ("SKIP", f"not enabled for --{current_mode} (modes={modes})")

        assert self.binary is not None
        case_type = case["type"]
        backup_dir_mode = case.get("backup_dir_mode", "isolated")
        case_tmp_dir, backup_dir, tmp_obj = self._prepare_case_dirs(case_id, backup_dir_mode)

        vars_ctx: Dict[str, Any] = {
            "backup_dir": str(backup_dir) if backup_dir else "",
            "case_tmp_dir": str(case_tmp_dir),
            "baseline": {},
        }

        try:
            if case.get("setup"):
                _perform_setup(case["setup"], backup_dir, case_tmp_dir, vars_ctx)

            if case_type == "cli":
                self._run_cli_case(case, vars_ctx)
            elif case_type == "mcp_session":
                self._run_mcp_case(case, backup_dir, backup_dir_mode, vars_ctx)
            else:
                raise ValueError(f"Unknown case type: {case_type!r}")
            return ("PASS", "")
        except (CaseFailure, StdoutPurityError, McpTimeoutError, KeyError, ValueError) as exc:
            return ("FAIL", str(exc))
        finally:
            if tmp_obj is not None:
                tmp_obj.cleanup()

    def _run_cli_case(self, case: Dict[str, Any], vars_ctx: Dict[str, Any]) -> None:
        assert self.binary is not None
        commands = case.get("commands")
        if commands is None:
            commands = [
                {
                    "name": case["id"],
                    "args": case.get("args", []),
                    "env": case.get("env", {}),
                    "stdin_text": case.get("stdin_text"),
                    "assert_common": case.get("assert_common", []),
                    "assert_mock": case.get("assert_mock", []),
                    "assert_live": case.get("assert_live", []),
                }
            ]

        for idx, cmd_spec in enumerate(commands):
            raw_args = substitute_vars(cmd_spec.get("args", []), vars_ctx)
            args = [str(a) for a in raw_args]
            # Safety guardrail: never run live USB HID probe without --help
            if args and args[0] == "probe" and "--help" not in args and "-h" not in args:
                raise CaseFailure("Refusing to run non-help `probe` command in E2E runner")

            env = os.environ.copy()
            for k, v in substitute_vars(cmd_spec.get("env", {}), vars_ctx).items():
                env[k] = str(v)

            proc = subprocess.run(
                [str(self.binary), *args],
                input=cmd_spec.get("stdin_text"),
                capture_output=True,
                text=True,
                env=env,
                timeout=float(cmd_spec.get("timeout", 5.0)),
            )
            ctx = {
                "exit_code": proc.returncode,
                "stdout": proc.stdout,
                "stderr": proc.stderr,
                "stdout_pure": True,
                "backup_entry_delta": 0,
                "backup_file_delta": 0,
                "backup_dir_files": [],
                "backup_dir_temp_files": [],
            }
            label = f"{case['id']}.{cmd_spec.get('name', f'cmd_{idx}')}"
            self._check_step_assertions(cmd_spec, ctx, vars_ctx, label)

    def _check_step_assertions(
        self,
        spec: Dict[str, Any],
        ctx: Dict[str, Any],
        vars_ctx: Dict[str, Any],
        label: str,
    ) -> None:
        common = spec.get("assert_common", spec.get("assert", []))
        AssertionEngine.check_all(common, ctx, vars_ctx, self.live, step_label=label)
        if self.live:
            AssertionEngine.check_all(
                spec.get("assert_live", []), ctx, vars_ctx, self.live, step_label=label
            )
        else:
            AssertionEngine.check_all(
                spec.get("assert_mock", []), ctx, vars_ctx, self.live, step_label=label
            )

    def _run_mcp_case(
        self,
        case: Dict[str, Any],
        backup_dir: Optional[Path],
        backup_dir_mode: str,
        vars_ctx: Dict[str, Any],
    ) -> None:
        assert self.binary is not None
        cmd = [str(self.binary), "serve"]
        if not self.live:
            cmd.append("--mock")
        if backup_dir_mode != "omit" and backup_dir is not None:
            cmd.extend(["--backup-dir", str(backup_dir)])
        for extra in substitute_vars(case.get("extra_args", []), vars_ctx):
            cmd.append(str(extra))

        env = {
            k: str(v)
            for k, v in substitute_vars(case.get("env", {}), vars_ctx).items()
        }
        timeout = 10.0 if self.live else 5.0
        client = McpStdioClient(cmd, env=env, default_timeout=timeout, verbose=self.verbose)

        closed_cleanly = False
        first_error: Optional[BaseException] = None
        try:
            if case.get("auto_initialize", True):
                client.initialize(timeout=timeout)

            # Baseline capture phase (populates $baseline.*)
            for cap_idx, cap_step in enumerate(case.get("capture", [])):
                self._execute_step(
                    client,
                    cap_step,
                    backup_dir,
                    vars_ctx,
                    label=f"{case['id']}.capture[{cap_idx}]",
                    is_capture=True,
                )

            # Main steps
            for step_idx, step in enumerate(case.get("steps", [])):
                step_name = step.get("name", f"step_{step_idx}")
                res = self._execute_step(
                    client,
                    step,
                    backup_dir,
                    vars_ctx,
                    label=f"{case['id']}.{step_name}",
                    is_capture=False,
                )
                if res == "CLOSED":
                    closed_cleanly = True
        except BaseException as exc:
            first_error = exc
            raise
        finally:
            teardown_errors: List[str] = []
            teardown_steps = case.get("teardown", [])
            if teardown_steps and not closed_cleanly and client.proc.poll() is None:
                for td_idx, td_step in enumerate(teardown_steps):
                    td_name = td_step.get("name", f"teardown_{td_idx}")
                    try:
                        self._execute_step(
                            client,
                            td_step,
                            backup_dir,
                            vars_ctx,
                            label=f"{case['id']}.teardown.{td_name}",
                            is_capture=False,
                        )
                    except BaseException as td_exc:
                        teardown_errors.append(f"{td_name}: {td_exc}")
            try:
                if not closed_cleanly and first_error is None:
                    rc = client.close_and_wait(timeout=5.0)
                    expected_rc = case.get("expected_exit_code", 0)
                    if rc != expected_rc:
                        raise CaseFailure(
                            f"{case['id']}: expected clean EOF exit code {expected_rc}, got {rc}. "
                            f"stderr:\n{client.stderr_text}"
                        )
                else:
                    client.terminate()
            finally:
                if teardown_errors and first_error is None:
                    raise CaseFailure(
                        f"{case['id']}: teardown error(s): {'; '.join(teardown_errors)}"
                    )

    def _execute_step(
        self,
        client: McpStdioClient,
        step: Dict[str, Any],
        backup_dir: Optional[Path],
        vars_ctx: Dict[str, Any],
        label: str,
        is_capture: bool,
    ) -> str:
        if "when" in step and not evaluate_when(step["when"], vars_ctx, self.live):
            return "SKIPPED"

        action = step.get("action")
        snap_before = snapshot_backup_dir(backup_dir)

        if action == "close_stdin":
            rc = client.close_and_wait(timeout=float(step.get("timeout", 5.0)))
            snap_after = snapshot_backup_dir(backup_dir)
            ctx = build_response_context(
                None,
                snap_before,
                snap_after,
                backup_dir,
                client.stdout_purity_ok,
                client.stderr_text,
                exit_code=rc,
            )
            self._check_step_assertions(step, ctx, vars_ctx, label)
            return "CLOSED"

        if action == "corrupt_latest_backup":
            _corrupt_latest_backup(backup_dir)
            snap_after = snapshot_backup_dir(backup_dir)
            ctx = build_response_context(
                None,
                snap_before,
                snap_after,
                backup_dir,
                client.stdout_purity_ok,
                client.stderr_text,
            )
            self._check_step_assertions(step, ctx, vars_ctx, label)
            return "OK"

        if action == "check_backup_dir":
            snap_after = snapshot_backup_dir(backup_dir)
            ctx = build_response_context(
                None,
                snap_before,
                snap_after,
                backup_dir,
                client.stdout_purity_ok,
                client.stderr_text,
            )
            self._check_step_assertions(step, ctx, vars_ctx, label)
            return "OK"

        if "pipeline" in step:
            reqs: List[Tuple[str, Optional[Dict[str, Any]]]] = []
            for item in step["pipeline"]:
                m = item["method"]
                p = substitute_vars(item.get("params"), vars_ctx)
                reqs.append((m, p))
            responses = client.send_pipelined(reqs, timeout=step.get("timeout"))
            snap_after = snapshot_backup_dir(backup_dir)
            sub_ctxs = [
                build_response_context(
                    resp,
                    snap_before,
                    snap_after,
                    backup_dir,
                    client.stdout_purity_ok,
                    client.stderr_text,
                )
                for resp in responses
            ]
            ctx = build_response_context(
                responses[0] if responses else None,
                snap_before,
                snap_after,
                backup_dir,
                client.stdout_purity_ok,
                client.stderr_text,
            )
            ctx["pipeline"] = sub_ctxs
            if step.get("save"):
                _apply_save(
                    step["save"],
                    ctx,
                    vars_ctx,
                    target_subdict="baseline" if is_capture else None,
                )
            self._check_step_assertions(step, ctx, vars_ctx, label)
            return "OK"

        if "raw_line" in step:
            raw_line = substitute_vars(step["raw_line"], vars_ctx)
            resp = client.send_raw_line(
                str(raw_line),
                expect_response=bool(step.get("expect_response", True)),
                timeout=step.get("timeout"),
            )
            snap_after = snapshot_backup_dir(backup_dir)
            ctx = build_response_context(
                resp,
                snap_before,
                snap_after,
                backup_dir,
                client.stdout_purity_ok,
                client.stderr_text,
            )
            self._check_step_assertions(step, ctx, vars_ctx, label)
            return "OK"

        if step.get("notification", False):
            method = step["method"]
            params = substitute_vars(step.get("params"), vars_ctx)
            client.send_notification(method, params)
            snap_after = snapshot_backup_dir(backup_dir)
            ctx = build_response_context(
                None,
                snap_before,
                snap_after,
                backup_dir,
                client.stdout_purity_ok,
                client.stderr_text,
            )
            self._check_step_assertions(step, ctx, vars_ctx, label)
            return "OK"

        # Standard JSON-RPC request
        method = step["method"]
        params = substitute_vars(step.get("params"), vars_ctx)
        resp = client.request(method, params, timeout=step.get("timeout"))
        snap_after = snapshot_backup_dir(backup_dir)
        ctx = build_response_context(
            resp,
            snap_before,
            snap_after,
            backup_dir,
            client.stdout_purity_ok,
            client.stderr_text,
        )
        if step.get("save"):
            _apply_save(
                step["save"],
                ctx,
                vars_ctx,
                target_subdict="baseline" if is_capture else None,
            )
        self._check_step_assertions(step, ctx, vars_ctx, label)
        return "OK"


# ---------------------------------------------------------------------------
# Case Loading & Validation
# ---------------------------------------------------------------------------


def load_tier_files(tier: str) -> List[Tuple[Path, Dict[str, Any]]]:
    if tier == "all":
        selected = [1, 2, 3, 4]
    else:
        selected = [int(tier)]
    loaded: List[Tuple[Path, Dict[str, Any]]] = []
    for t in selected:
        fpath = CASES_DIR / TIER_FILES[t]
        data = json.loads(fpath.read_text(encoding="utf-8"))
        loaded.append((fpath, data))
    return loaded


def _validate_case_assertions(case: Dict[str, Any]) -> None:
    """Validate assertion schemas across a case's commands, steps, capture, and teardown."""
    cid = case.get("id", "<unknown>")

    def _check_assert_one(a: Any, where: str) -> None:
        if not isinstance(a, dict):
            raise AssertionError(f"{where}: assertion must be dict")
        keys = set(a.keys()) - {"path", "when"}
        if not keys or not keys.issubset(SUPPORTED_OPERATORS):
            raise AssertionError(f"{where}: unsupported operators {keys - SUPPORTED_OPERATORS}")
        if "any_of" in a:
            branches = a["any_of"]
            if not isinstance(branches, list) or not branches:
                raise AssertionError(f"{where}: any_of must be a non-empty list")
            for branch_idx, branch in enumerate(branches):
                branch_where = f"{where}.any_of[{branch_idx}]"
                if isinstance(branch, list):
                    if not branch:
                        raise AssertionError(f"{branch_where}: any_of branch list must be non-empty")
                    _check_assert_list(branch, branch_where)
                elif isinstance(branch, dict):
                    _check_assert_one(branch, branch_where)
                else:
                    raise AssertionError(f"{branch_where}: any_of branch must be dict or list")

    def _check_assert_list(alist: Any, where: str) -> None:
        if alist is None:
            return
        if not isinstance(alist, list):
            raise AssertionError(f"{where}: assertions must be a list")
        for a in alist:
            _check_assert_one(a, where)

    for cmd in case.get("commands", []):
        for key in ("assert_common", "assert_mock", "assert_live", "assert"):
            _check_assert_list(cmd.get(key), f"{cid}.commands")
    for key in ("assert_common", "assert_mock", "assert_live", "assert"):
        _check_assert_list(case.get(key), cid)
    for step in case.get("steps", []) + case.get("capture", []) + case.get("teardown", []):
        for key in ("assert_common", "assert_mock", "assert_live", "assert"):
            _check_assert_list(step.get(key), f"{cid}.{step.get('name', 'step')}")


def validate_case_suite() -> Dict[str, Any]:
    """Validate JSON syntax, unique IDs, tier counts, feature areas, and assertion schemas."""
    seen_ids: Dict[str, Path] = {}
    tier_counts: Dict[int, int] = {}
    tier_fa_counts: Dict[int, Dict[str, int]] = {}

    for tier_num, filename in TIER_FILES.items():
        fpath = CASES_DIR / filename
        if not fpath.exists():
            raise AssertionError(f"Missing case file: {fpath}")
        data = json.loads(fpath.read_text(encoding="utf-8"))
        if data.get("tier") != tier_num:
            raise AssertionError(f"{fpath}: expected tier={tier_num}, got {data.get('tier')}")
        cases = data.get("cases")
        if not isinstance(cases, list):
            raise AssertionError(f"{fpath}: 'cases' must be a list")

        tier_counts[tier_num] = len(cases)
        fa_counts: Dict[str, int] = {}

        for case in cases:
            cid = case.get("id")
            if not isinstance(cid, str) or not cid:
                raise AssertionError(f"{fpath}: case missing non-empty 'id'")
            if cid in seen_ids:
                raise AssertionError(f"Duplicate case id {cid!r} in {fpath} and {seen_ids[cid]}")
            seen_ids[cid] = fpath

            fa = case.get("feature_area")
            if not isinstance(fa, str) or fa not in EXPECTED_FEATURE_AREAS:
                raise AssertionError(f"{cid}: invalid feature_area {fa!r}")
            fa_counts[fa] = fa_counts.get(fa, 0) + 1

            ctype = case.get("type")
            if ctype not in ("cli", "mcp_session"):
                raise AssertionError(f"{cid}: invalid type {ctype!r}")

            modes = case.get("modes")
            if not isinstance(modes, list) or not modes or not set(modes).issubset({"mock", "live"}):
                raise AssertionError(f"{cid}: invalid modes {modes!r}")

            # Validate assertion operators across commands/steps/teardown
            _validate_case_assertions(case)

        tier_fa_counts[tier_num] = fa_counts

    # Enforce exact coverage thresholds
    if tier_counts[1] != 59:
        raise AssertionError(f"Tier 1 expected 59 cases, got {tier_counts[1]}")
    for fa in EXPECTED_FEATURE_AREAS:
        c = tier_fa_counts[1].get(fa, 0)
        if c < 5:
            raise AssertionError(f"Tier 1 {fa} expected >=5 cases, got {c}")

    if tier_counts[2] != 50:
        raise AssertionError(f"Tier 2 expected 50 cases, got {tier_counts[2]}")
    for fa in EXPECTED_FEATURE_AREAS:
        c = tier_fa_counts[2].get(fa, 0)
        if c != 5:
            raise AssertionError(f"Tier 2 {fa} expected 5 cases, got {c}")

    if tier_counts[3] != 11:
        raise AssertionError(f"Tier 3 expected 11 cases, got {tier_counts[3]}")
    if tier_counts[4] != 5:
        raise AssertionError(f"Tier 4 expected 5 cases, got {tier_counts[4]}")

    total = sum(tier_counts.values())
    if total != 125:
        raise AssertionError(f"Expected 125 total cases, got {total}")

    return {
        "total": total,
        "tier_counts": tier_counts,
        "tier_fa_counts": tier_fa_counts,
    }


# ---------------------------------------------------------------------------
# Internal Mock Stdio MCP Server (used exclusively by --self-test)
# ---------------------------------------------------------------------------


def _run_internal_mock_stdio_server(argv: List[str]) -> int:
    parser = argparse.ArgumentParser(prog="mock-nuphy-mcp")
    sub = parser.add_subparsers(dest="cmd")
    p_serve = sub.add_parser("serve")
    p_serve.add_argument("--mock", action="store_true")
    p_serve.add_argument("--backup-dir", default=None)
    p_serve.add_argument("--_inject-stdout-banner", action="store_true")
    p_serve.add_argument("--_use-content-text-only", action="store_true")
    p_serve.add_argument("--_fail-restore-backup", action="store_true")
    args = parser.parse_args(argv)

    if args.cmd != "serve":
        sys.stderr.write("unknown command\n")
        return 2

    if args._inject_stdout_banner:
        sys.stdout.write("WARN: banner accidentally printed to stdout!\n")
        sys.stdout.flush()

    backup_dir = Path(
        args.backup_dir or os.environ.get("NUPHY_MCP_BACKUP_DIR") or "/tmp/unused_mock_bkp"
    )
    backup_dir.mkdir(parents=True, exist_ok=True)
    state = {
        "level1_minutes": 6,
        "level2_minutes": 24,
        "auto_sleep": True,
        "reserved_byte": 4,
        "accessory": "knob",
        "per_key_rgb": False,
        "backups": [],
    }
    counter = 0

    def _sync_state() -> None:
        sf = os.environ.get("NUPHY_E2E_SELF_TEST_STATE")
        if sf:
            Path(sf).write_text(json.dumps({"level1_minutes": state["level1_minutes"]}), encoding="utf-8")

    _sync_state()

    def _reply(msg_id: Any, result: Any = None, error: Any = None) -> None:
        obj: Dict[str, Any] = {"jsonrpc": "2.0", "id": msg_id}
        if error is not None:
            obj["error"] = error
        else:
            obj["result"] = result
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
        sys.stdout.flush()

    def _tool_ok(payload: Any) -> Dict[str, Any]:
        txt = json.dumps(payload, separators=(",", ":"))
        out: Dict[str, Any] = {"content": [{"type": "text", "text": txt}], "isError": False}
        if not args._use_content_text_only:
            out["structuredContent"] = payload
        return out

    for raw in sys.stdin:
        line = raw.rstrip("\r\n")
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            _reply(None, error={"code": -32700, "message": "Parse error"})
            continue

        if (
            not isinstance(req, dict)
            or req.get("jsonrpc") != "2.0"
            or not isinstance(req.get("method"), str)
        ):
            sys.stdout.write(
                json.dumps(
                    {"jsonrpc": "2.0", "error": {"code": -32600, "message": "Invalid request"}},
                    separators=(",", ":"),
                )
                + "\n"
            )
            sys.stdout.flush()
            continue

        method = req.get("method")
        req_id = req.get("id")
        if req_id is None:
            # Notification
            continue
        params = req.get("params") or {}

        if method == "initialize":
            _reply(
                req_id,
                {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {"tools": {}, "resources": {}},
                    "serverInfo": {"name": "nuphy-mcp", "version": "0.1.0"},
                },
            )
        elif method == "resources/list":
            _reply(
                req_id,
                {
                    "resources": [
                        {"uri": u, "name": u, "mimeType": "application/json"}
                        for u in EXPECTED_9_RESOURCES
                    ]
                },
            )
        elif method == "tools/list":
            _reply(
                req_id,
                {
                    "tools": [
                        {
                            "name": t,
                            "description": f"Mock {t}",
                            "inputSchema": {"type": "object", "properties": {}},
                        }
                        for t in EXPECTED_15_TOOLS
                    ]
                },
            )
        elif method == "resources/read":
            uri = params.get("uri", "")
            if uri == "nuphy://device/info":
                payload = {
                    "connected": True,
                    "firmware_version": "2.0.0.7",
                    "os_mode": "mac",
                    "capabilities": {"per_key_rgb": state["per_key_rgb"], "light_state_len": 22},
                }
                _reply(
                    req_id,
                    {
                        "contents": [
                            {
                                "uri": uri,
                                "mimeType": "application/json",
                                "text": json.dumps(payload),
                            }
                        ]
                    },
                )
            else:
                _reply(req_id, error={"code": -32602, "message": f"Unknown URI: {uri}"})
        elif method == "tools/call":
            tname = params.get("name")
            targs = params.get("arguments") or {}
            if tname == "get_settings":
                _reply(
                    req_id,
                    _tool_ok(
                        {
                            "auto_sleep": state["auto_sleep"],
                            "level1_minutes": state["level1_minutes"],
                            "level2_minutes": state["level2_minutes"],
                            "reserved_byte": state["reserved_byte"],
                            "accessory": state["accessory"],
                        }
                    ),
                )
            elif tname == "update_settings":
                new_l1 = targs.get("level1_minutes", state["level1_minutes"])
                if not isinstance(new_l1, int) or isinstance(new_l1, bool) or not (5 <= new_l1 <= 127):
                    _reply(
                        req_id,
                        {
                            "content": [{"type": "text", "text": "Validation: level1_minutes out of range"}],
                            "isError": True,
                        },
                    )
                    continue
                if new_l1 == state["level1_minutes"]:
                    _reply(
                        req_id,
                        _tool_ok(
                            {
                                "applied": False,
                                "backup_id": None,
                                "diff": [],
                                "verified": True,
                            }
                        ),
                    )
                    continue
                diff = [{"field": "level1_minutes", "before": state["level1_minutes"], "after": new_l1}]
                if targs.get("dry_run"):
                    _reply(
                        req_id,
                        _tool_ok(
                            {
                                "applied": False,
                                "backup_id": None,
                                "diff": diff,
                                "verified": False,
                            }
                        ),
                    )
                    continue
                counter += 1
                bid = f"bkp-{counter:04d}"
                bkp_data = {"backup_id": bid, "level1_minutes": state["level1_minutes"]}
                (backup_dir / f"{bid}.json").write_text(json.dumps(bkp_data), encoding="utf-8")
                state["backups"].append(bkp_data)
                state["level1_minutes"] = new_l1
                _sync_state()
                _reply(
                    req_id,
                    _tool_ok(
                        {
                            "applied": True,
                            "backup_id": bid,
                            "diff": diff,
                            "verified": True,
                        }
                    ),
                )
            elif tname == "restore_backup":
                if args._fail_restore_backup:
                    _reply(
                        req_id,
                        {
                            "content": [{"type": "text", "text": "Injected restore_backup failure"}],
                            "isError": True,
                        },
                    )
                    continue
                bid = targs.get("backup_id", "")
                match = next((b for b in state["backups"] if b["backup_id"] == bid), None)
                if not match:
                    _reply(
                        req_id,
                        {
                            "content": [{"type": "text", "text": f"Backup not found: {bid}"}],
                            "isError": True,
                        },
                    )
                    continue
                diff = [
                    {
                        "field": "level1_minutes",
                        "before": state["level1_minutes"],
                        "after": match["level1_minutes"],
                    }
                ]
                state["level1_minutes"] = match["level1_minutes"]
                _sync_state()
                _reply(
                    req_id,
                    _tool_ok(
                        {
                            "applied": True,
                            "backup_id": bid,
                            "diff": diff,
                            "verified": True,
                        }
                    ),
                )
            elif tname == "set_per_key_rgb":
                if not state["per_key_rgb"]:
                    _reply(
                        req_id,
                        {
                            "content": [{"type": "text", "text": "Firmware error: per_key_rgb unsupported"}],
                            "isError": True,
                        },
                    )
                else:
                    _reply(req_id, _tool_ok({"applied": True, "backup_id": "pk-1", "diff": [], "verified": True}))
            else:
                _reply(req_id, error={"code": -32601, "message": f"Unknown tool: {tname}"})
        else:
            _reply(req_id, error={"code": -32601, "message": f"Method not found: {method}"})
    return 0


# ---------------------------------------------------------------------------
# Embedded --self-test Unittest Suite
# ---------------------------------------------------------------------------


class E2EHarnessSelfTest(unittest.TestCase):
    """Offline self-test suite verifying MCP framing, assertions, teardown, and all 125 cases."""

    def test_a_mcp_handshake_resources_tools_structured_and_text_modes(self) -> None:
        for text_only in (False, True):
            with self.subTest(text_only=text_only), tempfile.TemporaryDirectory() as tmp:
                bdir = Path(tmp) / "backups"
                cmd = [
                    sys.executable,
                    str(Path(__file__).resolve()),
                    "--_mock-stdio-server",
                    "serve",
                    "--mock",
                    "--backup-dir",
                    str(bdir),
                ]
                if text_only:
                    cmd.append("--_use-content-text-only")

                client = McpStdioClient(cmd, default_timeout=5.0)
                try:
                    init_resp = client.initialize()
                    self.assertEqual(init_resp["result"]["serverInfo"]["name"], "nuphy-mcp")

                    res_list = client.request("resources/list", {})
                    uris = [r["uri"] for r in res_list["result"]["resources"]]
                    self.assertEqual(set(uris), set(EXPECTED_9_RESOURCES))

                    tools_list = client.request("tools/list", {})
                    names = [t["name"] for t in tools_list["result"]["tools"]]
                    self.assertEqual(set(names), set(EXPECTED_15_TOOLS))

                    res_read = client.request("resources/read", {"uri": "nuphy://device/info"})
                    rjson = extract_resource_json(res_read)
                    self.assertEqual(rjson["firmware_version"], "2.0.0.7")

                    # Concurrent pipelined calls
                    piped = client.send_pipelined(
                        [
                            ("tools/call", {"name": "get_settings", "arguments": {}}),
                            ("tools/call", {"name": "get_settings", "arguments": {}}),
                        ]
                    )
                    self.assertEqual(len(piped), 2)
                    self.assertNotEqual(piped[0]["id"], piped[1]["id"])
                    self.assertEqual(extract_tool_json(piped[0])["level1_minutes"], 6)

                    # Raw malformed JSON line recovery
                    err_resp = client.send_raw_line("{not valid json")
                    self.assertIsNotNone(err_resp)
                    assert err_resp is not None
                    self.assertEqual(err_resp["error"]["code"], -32700)

                    rc = client.close_and_wait()
                    self.assertEqual(rc, 0)
                    self.assertTrue(client.stdout_purity_ok)
                finally:
                    client.terminate()

    def test_b_stdout_purity_violation_detected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cmd = [
                sys.executable,
                str(Path(__file__).resolve()),
                "--_mock-stdio-server",
                "serve",
                "--mock",
                "--backup-dir",
                tmp,
                "--_inject-stdout-banner",
            ]
            client = McpStdioClient(cmd, default_timeout=5.0)
            try:
                with self.assertRaises(StdoutPurityError):
                    client.initialize()
                self.assertFalse(client.stdout_purity_ok)
            finally:
                client.terminate()

    def test_c_vars_when_backup_delta_and_finally_teardown_on_failure(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            bdir = Path(tmp) / "bkp"
            vars_ctx: Dict[str, Any] = {
                "backup_dir": str(bdir),
                "baseline": {"device": {"capabilities": {"per_key_rgb": False}}},
            }
            cmd = [
                sys.executable,
                str(Path(__file__).resolve()),
                "--_mock-stdio-server",
                "serve",
                "--mock",
                "--backup-dir",
                str(bdir),
            ]
            client = McpStdioClient(cmd, default_timeout=5.0)
            try:
                client.initialize()

                # Verify when branching skips true branch and runs false branch
                self.assertFalse(
                    evaluate_when(
                        {"path": "$baseline.device.capabilities.per_key_rgb", "equals": True},
                        vars_ctx,
                        live=True,
                    )
                )
                self.assertTrue(
                    evaluate_when(
                        {"path": "$baseline.device.capabilities.per_key_rgb", "equals": False},
                        vars_ctx,
                        live=True,
                    )
                )

                # Dry run creates 0 backups
                snap0 = snapshot_backup_dir(bdir)
                r_dry = client.request(
                    "tools/call",
                    {"name": "update_settings", "arguments": {"level1_minutes": 10, "dry_run": True}},
                )
                snap1 = snapshot_backup_dir(bdir)
                ctx_dry = build_response_context(r_dry, snap0, snap1, bdir, True, "")
                AssertionEngine.check_all(
                    [
                        {"path": "tool_json.applied", "equals": False},
                        {"path": "tool_json.backup_id", "equals": None},
                        {"backup_count_delta": 0},
                    ],
                    ctx_dry,
                    vars_ctx,
                    live=False,
                )

                # Mutate + save + deliberately fail mid-test, verifying finally teardown restores 6
                runner = CaseRunner(binary=None, live=False)
                # Build an inline case using our mock server via a tiny wrapper script
                wrapper = Path(tmp) / "mock_bin.py"
                wrapper.write_text(
                    f"#!{sys.executable}\n"
                    "import subprocess, sys\n"
                    f"sys.exit(subprocess.call([sys.executable, {str(Path(__file__).resolve())!r}, '--_mock-stdio-server', *sys.argv[1:]]))\n",
                    encoding="utf-8",
                )
                wrapper.chmod(0o755)
                runner.binary = wrapper

                failing_case = {
                    "id": "SELF-TEARDOWN",
                    "feature_area": "FA-10",
                    "type": "mcp_session",
                    "modes": ["mock"],
                    "capture": [
                        {
                            "method": "tools/call",
                            "params": {"name": "get_settings", "arguments": {}},
                            "save": {"orig_l1": "tool_json.level1_minutes"},
                        }
                    ],
                    "steps": [
                        {
                            "name": "mutate",
                            "method": "tools/call",
                            "params": {"name": "update_settings", "arguments": {"level1_minutes": 14}},
                            "save": {"bkp_id": "tool_json.backup_id"},
                            "assert_common": [{"backup_count_delta": 1}],
                        },
                        {
                            "name": "deliberate_fail",
                            "method": "tools/call",
                            "params": {"name": "get_settings", "arguments": {}},
                            "assert_common": [
                                {"path": "tool_json.level1_minutes", "equals": 999}
                            ],
                        },
                    ],
                    "teardown": [
                        {
                            "name": "restore",
                            "method": "tools/call",
                            "params": {
                                "name": "restore_backup",
                                "arguments": {"backup_id": "${bkp_id}"},
                            },
                            "assert_common": [
                                {"path": "tool_json.applied", "equals": True},
                                {"path": "tool_json.diff[0].after", "equals": "$baseline.orig_l1"},
                            ],
                        }
                    ],
                }
                client.close_and_wait()
                state_file = Path(tmp) / "mock_state.json"
                failing_case["env"] = {"NUPHY_E2E_SELF_TEST_STATE": str(state_file)}
                status, detail = runner.run_case(failing_case)
                self.assertEqual(status, "FAIL")
                self.assertIn("999", detail)
                restored_state = json.loads(state_file.read_text(encoding="utf-8"))
                self.assertEqual(restored_state["level1_minutes"], 6)
            finally:
                client.terminate()

    def test_d_all_four_json_case_files_valid_and_meet_exact_counts(self) -> None:
        summary = validate_case_suite()
        self.assertEqual(summary["total"], 125)
        self.assertEqual(summary["tier_counts"], {1: 59, 2: 50, 3: 11, 4: 5})
        for fa in EXPECTED_FEATURE_AREAS:
            self.assertGreaterEqual(summary["tier_fa_counts"][1][fa], 5)
            self.assertEqual(summary["tier_fa_counts"][2][fa], 5)

    def test_e_temp_files_and_backup_count_delta(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            bdir = Path(tmp) / "backups"
            entries = bdir / "entries"
            entries.mkdir(parents=True, exist_ok=True)

            snap_empty = snapshot_backup_dir(bdir)

            # Root index.lock + index.json without any entry .json must fail backup_count_delta: 1
            (bdir / "index.lock").write_text("", encoding="utf-8")
            (bdir / "index.json").write_text("[]", encoding="utf-8")
            self.assertEqual(has_temp_files(bdir), [])

            snap_lock_only = snapshot_backup_dir(bdir)
            ctx_lock_only = build_response_context(None, snap_empty, snap_lock_only, bdir, True, "")
            AssertionEngine.check_one({"no_temp_files_in_backup_dir": True}, ctx_lock_only, {}, live=False)
            with self.assertRaises(CaseFailure):
                AssertionEngine.check_one({"backup_count_delta": 1}, ctx_lock_only, {}, live=False)

            # Adding a real entry (.json + .bin) passes backup_count_delta: 1 and still allows root index.lock
            (entries / "bkp-1.bin").write_bytes(b"\x01\x02")
            (entries / "bkp-1.json").write_text("{}", encoding="utf-8")
            snap_with_entry = snapshot_backup_dir(bdir)
            ctx_with_entry = build_response_context(None, snap_empty, snap_with_entry, bdir, True, "")
            AssertionEngine.check_all(
                [{"backup_count_delta": 1}, {"no_temp_files_in_backup_dir": True}],
                ctx_with_entry,
                {},
                live=False,
            )

            # Duplicate entry (entry_delta=2, file_delta=4) must fail backup_count_delta: 1
            (entries / "bkp-2.json").write_text("{}", encoding="utf-8")
            snap_two_entries = snapshot_backup_dir(bdir)
            ctx_two_entries = build_response_context(None, snap_empty, snap_two_entries, bdir, True, "")
            with self.assertRaises(CaseFailure):
                AssertionEngine.check_one({"backup_count_delta": 1}, ctx_two_entries, {}, live=False)

            # Stray .lock / .tmp* / .part / .swp files must all be flagged
            stray_paths = [
                bdir / "other.lock",
                entries / "stray.lock",
                entries / ".bkp-1.bin.tmp.123.0",
                bdir / ".index.json.tmp.123.0",
                bdir / ".tmp_stage",
                bdir / "partial.tmp",
                bdir / "partial.part",
                bdir / "edit.swp",
            ]
            for p in stray_paths:
                p.write_text("x", encoding="utf-8")
            detected = has_temp_files(bdir)
            expected_rel = sorted(p.relative_to(bdir).as_posix() for p in stray_paths)
            self.assertEqual(detected, expected_rel)

            ctx_dirty = build_response_context(None, snap_empty, snap_two_entries, bdir, True, "")
            with self.assertRaises(CaseFailure):
                AssertionEngine.check_one({"no_temp_files_in_backup_dir": True}, ctx_dirty, {}, live=False)

    def test_f_id_omitted_invalid_request_error_routing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            bdir = Path(tmp) / "backups"
            cmd = [
                sys.executable,
                str(Path(__file__).resolve()),
                "--_mock-stdio-server",
                "serve",
                "--mock",
                "--backup-dir",
                str(bdir),
            ]
            client = McpStdioClient(cmd, default_timeout=5.0)
            try:
                client.initialize()

                # id-omitted -32600 routed to _null_id_queue and returned by send_raw_line
                err1 = client.send_raw_line('{"foo":"bar"}', expect_response=True)
                self.assertIsNotNone(err1)
                assert err1 is not None
                self.assertNotIn("id", err1)
                self.assertEqual(err1["error"]["code"], -32600)

                err2 = client.send_raw_line(
                    '{"jsonrpc":"1.0","id":99,"method":"ping"}',
                    expect_response=True,
                )
                self.assertIsNotNone(err2)
                assert err2 is not None
                self.assertNotIn("id", err2)
                self.assertEqual(err2["error"]["code"], -32600)

                # expect_response=False returns None when server produces no output
                snap = snapshot_backup_dir(bdir)
                quiet_resp = client.send_raw_line(
                    '{"jsonrpc":"2.0","method":"notifications/noop"}',
                    expect_response=False,
                )
                self.assertIsNone(quiet_resp)
                ctx_quiet = build_response_context(quiet_resp, snap, snap, bdir, True, "")
                AssertionEngine.check_one({"path": "response", "equals": None}, ctx_quiet, {}, live=False)

                # expect_response=False drains and returns unexpected reply so response==null fails
                unexpected = client.send_raw_line('{"foo":"bar"}', expect_response=False)
                self.assertIsNotNone(unexpected)
                assert unexpected is not None
                self.assertEqual(unexpected["error"]["code"], -32600)
                ctx_unexpected = build_response_context(unexpected, snap, snap, bdir, True, "")
                with self.assertRaises(CaseFailure):
                    AssertionEngine.check_one(
                        {"path": "response", "equals": None},
                        ctx_unexpected,
                        {},
                        live=False,
                    )

                # Subsequent normal request stays clean and uncontaminated
                settings_resp = client.request("tools/call", {"name": "get_settings", "arguments": {}})
                self.assertEqual(extract_tool_json(settings_resp)["level1_minutes"], 6)

                rc = client.close_and_wait()
                self.assertEqual(rc, 0)
                self.assertTrue(client.stdout_purity_ok)
            finally:
                client.terminate()

    def test_g_teardown_failure_causes_case_fail(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            wrapper = Path(tmp) / "mock_bin.py"
            wrapper.write_text(
                f"#!{sys.executable}\n"
                "import subprocess, sys\n"
                f"sys.exit(subprocess.call([sys.executable, {str(Path(__file__).resolve())!r}, '--_mock-stdio-server', *sys.argv[1:]]))\n",
                encoding="utf-8",
            )
            wrapper.chmod(0o755)
            runner = CaseRunner(binary=wrapper, live=False)

            case = {
                "id": "SELF-TD-FAIL",
                "feature_area": "FA-07",
                "type": "mcp_session",
                "modes": ["mock"],
                "extra_args": ["--_fail-restore-backup"],
                "steps": [
                    {
                        "name": "mutate",
                        "method": "tools/call",
                        "params": {"name": "update_settings", "arguments": {"level1_minutes": 10}},
                        "save": {"bak_id": "tool_json.backup_id"},
                        "assert_common": [{"path": "tool_json.applied", "equals": True}],
                    }
                ],
                "teardown": [
                    {
                        "name": "restore_settings",
                        "when": {"path": "$bak_id", "type_is": "string"},
                        "method": "tools/call",
                        "params": {"name": "restore_backup", "arguments": {"backup_id": "${bak_id}"}},
                        "assert_common": [
                            {"expect_error": False},
                            {"path": "tool_json.applied", "equals": True},
                            {"path": "tool_json.verified", "equals": True},
                        ],
                    }
                ],
            }
            status, detail = runner.run_case(case)
            self.assertEqual(status, "FAIL")
            self.assertIn("teardown error", detail)
            self.assertIn("expect_error=False", detail)

    def test_h_when_type_is_string_and_recursive_any_of_validation(self) -> None:
        # 1. Direct evaluate_when checks for null/missing/string
        self.assertFalse(evaluate_when({"path": "$bak_id", "type_is": "string"}, {}, live=True))
        self.assertFalse(
            evaluate_when({"path": "$bak_id", "type_is": "string"}, {"bak_id": None}, live=True)
        )
        self.assertFalse(
            evaluate_when({"path": "$bak_id", "type_is": "string"}, {"bak_id": 123}, live=True)
        )
        self.assertTrue(
            evaluate_when({"path": "$bak_id", "type_is": "string"}, {"bak_id": "bkp-1"}, live=True)
        )

        # 2. CaseRunner skips teardown when saved $bak_id is null (e.g. no-op write)
        with tempfile.TemporaryDirectory() as tmp:
            wrapper = Path(tmp) / "mock_bin.py"
            wrapper.write_text(
                f"#!{sys.executable}\n"
                "import subprocess, sys\n"
                f"sys.exit(subprocess.call([sys.executable, {str(Path(__file__).resolve())!r}, '--_mock-stdio-server', *sys.argv[1:]]))\n",
                encoding="utf-8",
            )
            wrapper.chmod(0o755)
            runner = CaseRunner(binary=wrapper, live=False)
            case = {
                "id": "SELF-WHEN-NULL",
                "feature_area": "FA-07",
                "type": "mcp_session",
                "modes": ["mock"],
                "extra_args": ["--_fail-restore-backup"],
                "steps": [
                    {
                        "name": "noop_write",
                        "method": "tools/call",
                        "params": {"name": "update_settings", "arguments": {"level1_minutes": 6}},
                        "save": {"bak_id": "tool_json.backup_id"},
                        "assert_common": [{"path": "tool_json.backup_id", "equals": None}],
                    }
                ],
                "teardown": [
                    {
                        "name": "restore_settings",
                        "when": {"path": "$bak_id", "type_is": "string"},
                        "method": "tools/call",
                        "params": {"name": "restore_backup", "arguments": {"backup_id": "${bak_id}"}},
                        "assert_common": [
                            {"expect_error": False},
                            {"path": "tool_json.verified", "equals": True},
                        ],
                    }
                ],
            }
            status, detail = runner.run_case(case)
            self.assertEqual(status, "PASS", detail)

        # 3. Recursive any_of validation rejects invalid operators in nested branches
        bad_dict_branch = {
            "id": "BAD-1",
            "steps": [
                {
                    "name": "s",
                    "assert_common": [
                        {"any_of": [{"path": "a", "equals": 1}, {"path": "b", "bogus_op": 2}]}
                    ],
                }
            ],
        }
        with self.assertRaises(AssertionError):
            _validate_case_assertions(bad_dict_branch)

        bad_list_branch = {
            "id": "BAD-2",
            "steps": [
                {
                    "name": "s",
                    "assert_common": [
                        {"any_of": [[{"path": "a", "equals": 1}], [{"path": "b", "invalid_op": 2}]]}
                    ],
                }
            ],
        }
        with self.assertRaises(AssertionError):
            _validate_case_assertions(bad_list_branch)

    def test_i_perform_setup_write_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            bdir = Path(tmp) / "backups"
            cdir = Path(tmp) / "case_tmp"
            _perform_setup(
                [
                    {
                        "op": "write_bytes",
                        "root": "backup_dir",
                        "path": "entries/test-bin.bin",
                        "bytes": [0x01, 0xFF, 0x80, 0x04],
                    },
                    {
                        "op": "write_bytes",
                        "root": "case_tmp_dir",
                        "path": "hex.bin",
                        "hex": "01 0a 18 04",
                    },
                ],
                bdir,
                cdir,
                {},
            )
            self.assertEqual((bdir / "entries" / "test-bin.bin").read_bytes(), b"\x01\xff\x80\x04")
            self.assertEqual((cdir / "hex.bin").read_bytes(), b"\x01\x0a\x18\x04")

            for bad_item in (
                {"op": "write_bytes", "path": "x.bin", "bytes": [256]},
                {"op": "write_bytes", "path": "x.bin", "bytes": [True]},
                {"op": "write_bytes", "path": "x.bin", "bytes": [1], "hex": "01"},
                {"op": "write_bytes", "path": "x.bin"},
            ):
                with self.assertRaises(ValueError):
                    _perform_setup([bad_item], bdir, cdir, {})

            with self.assertRaises(RuntimeError):
                _perform_setup(
                    [{"op": "write_bytes", "path": "../escape.bin", "bytes": [1]}],
                    bdir,
                    cdir,
                    {},
                )


# ---------------------------------------------------------------------------
# CLI Entrypoint
# ---------------------------------------------------------------------------


def _resolve_binary(explicit: Optional[str]) -> Optional[Path]:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        return p if p.is_file() else None
    for rel in ("target/debug/nuphy-mcp", "target/release/nuphy-mcp"):
        cand = (REPO_ROOT / rel).resolve()
        if cand.is_file():
            return cand
    return None


def main(argv: Optional[List[str]] = None) -> int:
    args_list = sys.argv[1:] if argv is None else argv
    if args_list and args_list[0] == "--_mock-stdio-server":
        return _run_internal_mock_stdio_server(args_list[1:])

    parser = argparse.ArgumentParser(
        description="Opaque-box E2E test runner for nuphy-mcp (stdio JSON-RPC 2.0)."
    )
    parser.add_argument(
        "--tier",
        choices=["1", "2", "3", "4", "all"],
        default="all",
        help="Select which tier case file(s) to execute (default: all).",
    )
    parser.add_argument(
        "--live",
        action="store_true",
        help="Run against live USB-connected keyboard (omits --mock and skips mock_only cases).",
    )
    parser.add_argument(
        "--binary",
        default=None,
        help="Path to compiled nuphy-mcp executable (default: target/debug or target/release).",
    )
    parser.add_argument(
        "--backup-dir",
        default=None,
        help="Base directory for isolated per-case backup folders (default: temporary directory).",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run offline unittest self-verification suite and validate all 4 case JSON files.",
    )
    parser.add_argument(
        "--verbose",
        action="store_true",
        help="Print per-step JSON-RPC traffic, stderr, and assertion details.",
    )
    args = parser.parse_args(args_list)

    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(E2EHarnessSelfTest)
        runner = unittest.TextTestRunner(verbosity=2 if args.verbose else 1)
        result = runner.run(suite)
        return 0 if result.wasSuccessful() else 1

    binary = _resolve_binary(args.binary)
    if binary is None:
        hint = args.binary or str(REPO_ROOT / "target/debug/nuphy-mcp")
        print(
            f"ERROR: nuphy-mcp binary not found at {hint}. Build it with `cargo build` or pass --binary <path>.",
            file=sys.stderr,
        )
        return 2

    try:
        validate_case_suite()
        tier_files = load_tier_files(args.tier)
    except (AssertionError, json.JSONDecodeError, OSError) as exc:
        print(f"ERROR: invalid E2E test suite: {exc}", file=sys.stderr)
        return 2

    base_bdir = Path(args.backup_dir).expanduser().resolve() if args.backup_dir else None
    if base_bdir is not None:
        base_bdir.mkdir(parents=True, exist_ok=True)

    case_runner = CaseRunner(
        binary=binary,
        live=args.live,
        base_backup_dir=base_bdir,
        verbose=args.verbose,
    )

    passed = 0
    skipped = 0
    failed = 0
    failures: List[Tuple[str, str]] = []

    mode_label = "live" if args.live else "mock"
    print(f"Running nuphy-mcp E2E suite (mode={mode_label}, tier={args.tier}, binary={binary})")

    for fpath, data in tier_files:
        print(f"\n== Tier {data['tier']}: {data.get('name', fpath.name)} ({len(data['cases'])} cases) ==")
        for case in data["cases"]:
            cid = case["id"]
            status, detail = case_runner.run_case(case)
            if status == "PASS":
                passed += 1
                if args.verbose:
                    print(f"  [PASS] {cid}: {case.get('description', '')}")
            elif status == "SKIP":
                skipped += 1
                if args.verbose:
                    print(f"  [SKIP] {cid}: {detail}")
            else:
                failed += 1
                failures.append((cid, detail))
                print(f"  [FAIL] {cid}: {detail}")

    print(f"\nSummary: {passed} passed, {skipped} skipped, {failed} failed")
    if failures:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
