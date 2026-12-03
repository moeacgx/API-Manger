"""离线验证真实编排代码与证据拒绝边界；模拟子进程结果不算 PostgreSQL 实跑。"""
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import ast
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import legacy_roundtrip as rt


SHA = "a" * 40
PLAN = "migration_v1_" + "b" * 64


class LegacyRoundtripTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="legacy-roundtrip-offline-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.harness = self.root / "legacy-harness"
        self.harness.mkdir()
        self.binary = self.harness / "migration_control"
        self.binary.write_bytes(b"offline-test-only")
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.stack.enter_context(patch.object(rt, "HARNESS", self.harness))
        self.proof = {"candidate_sha": SHA, "input_sha256": rt.digest(rt.FIXTURE), "plan_id": PLAN,
                      "phases": rt.PHASES, "applied": 8, "base_retained": 3,
                      "base_removed": 3, "bindings_applied": 0, "status": "passed"}

    def stamp(self):
        (self.harness / "stamp.json").write_text(json.dumps({
            "candidate_sha": SHA, "executable": str(self.binary),
            "executable_sha256": rt.digest(self.binary), "input_sha256": rt.digest(rt.FIXTURE)}))

    def test_strict_evidence_rejects_missing_extra_drift_and_partial_phases(self):
        self.assertEqual(rt.validate_evidence(self.proof, SHA, PLAN), self.proof)
        for key in self.proof:
            with self.subTest(key=key):
                changed = dict(self.proof)
                del changed[key]
                with self.assertRaisesRegex(RuntimeError, "BODY_EVIDENCE"):
                    rt.validate_evidence(changed, SHA, PLAN)
        for changed in ({**self.proof, "phases": rt.PHASES[:-1]},
                        {**self.proof, "candidate_sha": "c" * 40},
                        {**self.proof, "input_sha256": "d" * 64},
                        {**self.proof, "plan_id": "migration_v1_" + "e" * 64},
                        {**self.proof, "raw_records": []}, {**self.proof, "bindings_applied": 1}):
            with self.assertRaisesRegex(RuntimeError, "BODY_EVIDENCE"):
                rt.validate_evidence(changed, SHA, PLAN)

    def orchestration(self, failure=None, existing=False):
        self.stamp()
        queries, processes, emitted = [], [], []
        owner = None
        def sql(statement):
            nonlocal owner
            queries.append(statement)
            if statement.startswith("SELECT count(*)"):
                return "1" if existing else "0"
            if statement.startswith("CREATE DATABASE"):
                owner = statement.split()[-1]
            if statement.startswith("SELECT pg_get_userbyid"):
                return owner or ""
            if statement.startswith("SELECT coalesce(shobj_description"):
                return "legacy-roundtrip:" + json.loads((self.harness / "owner.json").read_text())["token"]
            return ""
        def execute(args, **kwargs):
            processes.append((args, kwargs))
            if failure == "timeout":
                raise subprocess.TimeoutExpired(args, 38)
            if failure != "skip":
                value = dict(self.proof)
                if failure == "partial":
                    value["phases"] = value["phases"][:-1]
                Path(kwargs["env"]["LEGACY_ROUNDTRIP_EVIDENCE"]).write_text(json.dumps(value))
            return SimpleNamespace(returncode=1 if failure == "exit" else 0)
        with patch.object(rt, "candidate", return_value=SHA), \
             patch.object(rt, "planner", return_value=PLAN) as planner, \
             patch.object(rt.ci, "sql", side_effect=sql), \
             patch.object(rt.subprocess, "run", side_effect=execute), \
             patch.object(rt.ci, "emit", side_effect=lambda *args: emitted.append(args)):
            if failure or existing:
                with self.assertRaises((RuntimeError, subprocess.TimeoutExpired)):
                    rt.run_stage({"new_root": self.root})
            else:
                rt.run_stage({"new_root": self.root})
            planner.assert_called_once_with(self.root, SHA)
        return queries, processes, emitted

    def test_complete_orchestration_consumes_exact_dossier_and_evidence(self):
        queries, processes, emitted = self.orchestration()
        self.assertEqual(emitted, [("legacy-roundtrip", self.proof)])
        args, options = processes[0]
        self.assertEqual(args, [str(self.binary), "--exact", rt.TEST, "--ignored", "--test-threads=1"])
        self.assertEqual(options["timeout"], 38)
        self.assertTrue(options["capture_output"])
        self.assertEqual(options["env"]["LEGACY_ROUNDTRIP_PLAN_ID"], PLAN)
        self.assertEqual(options["env"]["LEGACY_ROUNDTRIP_ISOLATED"], "1")
        self.assertNotIn("HTTP_PROXY", options["env"])
        self.assertIn("/migration_ledger_fixture", options["env"]["DATABASE_URL"])
        self.assertTrue(any(q == "DROP DATABASE migration_ledger_fixture WITH (FORCE)" for q in queries))
        self.assertTrue(queries[-1].startswith("DROP ROLE IF EXISTS legacy_roundtrip_"))
        self.assertFalse((self.harness / "owner.json").exists())

    def test_skip_exit_timeout_and_partial_never_pass_and_always_clean(self):
        for failure in ("skip", "exit", "timeout", "partial"):
            with self.subTest(failure=failure):
                proof = self.harness / "body.json"
                if proof.exists():
                    proof.unlink()
                queries, processes, emitted = self.orchestration(failure)
                self.assertEqual(len(processes), 1)
                self.assertEqual(emitted, [])
                self.assertIn("DROP DATABASE migration_ledger_fixture WITH (FORCE)", queries)
                self.assertFalse((self.harness / "owner.json").exists())

    def test_existing_database_never_created_or_dropped(self):
        queries, processes, emitted = self.orchestration(existing=True)
        self.assertEqual(processes, [])
        self.assertEqual(emitted, [])
        self.assertFalse(any(q.startswith(("CREATE", "DROP")) for q in queries))

    def test_cleanup_requires_exact_owned_role_and_never_drops_other_database(self):
        role = "legacy_roundtrip_" + "c" * 24
        token = "d" * 32
        (self.harness / "owner.json").write_text(json.dumps({"role": role,"token":token}))
        with patch.object(rt.ci, "sql", side_effect=["legacy-roundtrip:"+token,"shared_owner", ""]) as sql:
            rt.cleanup_database()
        self.assertEqual(sql.call_args_list[-1].args, (f"DROP ROLE IF EXISTS {role}",))
        self.assertFalse(any("DROP DATABASE" in c.args[0] for c in sql.call_args_list))
        (self.harness / "owner.json").write_text(json.dumps({"role": "package_owner","token":token}))
        with patch.object(rt.ci, "sql") as sql:
            with self.assertRaisesRegex(RuntimeError, "OWNER"):
                rt.cleanup_database()
            sql.assert_not_called()
        (self.harness / "owner.json").write_text(json.dumps({"role":role,"token":token}))
        with patch.object(rt.ci, "sql", return_value="unowned") as sql:
            with self.assertRaisesRegex(RuntimeError, "OWNER"):
                rt.cleanup_database()
            self.assertEqual(sql.call_count,1)

    def test_package_identity_and_real_planner_command(self):
        plan = {"mode": "dry_run_only", "version": 1, "plan_id": PLAN}
        good = SimpleNamespace(returncode=0, stderr=b"", stdout=json.dumps(plan).encode())
        bad = SimpleNamespace(returncode=2, stderr=b"MIG_CONTRACT\n", stdout=b"")
        manifest = {"format": 2, "application_sha": SHA, "recipe_sha": SHA}
        with patch.object(rt.ci, "verify", return_value=manifest), \
             patch.object(rt.subprocess, "run", side_effect=[good, good, bad]) as run:
            self.assertEqual(rt.planner(self.root, SHA), PLAN)
        first, second, third = run.call_args_list
        self.assertEqual(first.args[0], [str(self.root.resolve() / "bin/api-manger-migration-plan"), "dry-run"])
        self.assertEqual(first.kwargs["input"], rt.FIXTURE.read_bytes())
        self.assertEqual(second.kwargs["input"], rt.FIXTURE.read_bytes())
        self.assertFalse(json.loads(third.kwargs["input"])["sanitized"])
        self.assertNotIn("DATABASE_URL", first.kwargs["env"])
        for key, value in (("format", 1), ("application_sha", "c" * 40), ("recipe_sha", "d" * 40)):
            with patch.object(rt.ci, "verify", return_value={**manifest, key: value}), \
                 patch.object(rt.subprocess, "run") as run:
                with self.assertRaisesRegex(RuntimeError, "PACKAGE"):
                    rt.planner(self.root, SHA)
                run.assert_not_called()

    def test_planner_failure_non_determinism_and_bad_rejection(self):
        good = SimpleNamespace(returncode=0, stderr=b"", stdout=json.dumps(
            {"mode":"dry_run_only","version":1,"plan_id":PLAN}).encode())
        for outputs in ([SimpleNamespace(returncode=2, stderr=b"hidden", stdout=b"")],
                        [good, SimpleNamespace(returncode=0, stderr=b"", stdout=b"{}")],
                        [good, good, SimpleNamespace(returncode=0, stderr=b"", stdout=b"")]):
            with patch.object(rt.ci, "verify", return_value={"format":2,"application_sha":SHA,"recipe_sha":SHA}), \
                 patch.object(rt.subprocess, "run", side_effect=outputs):
                with self.assertRaises(RuntimeError):
                    rt.planner(self.root, SHA)

    def test_source_sha_dirty_tree_and_artifact_drift_refused(self):
        with patch.dict(os.environ, {"CANDIDATE_SHA": SHA}), \
             patch.object(rt.ci, "run", side_effect=[(SHA+"\n").encode(), b""]):
            self.assertEqual(rt.candidate(), SHA)
        for outputs in ([b"other\n"], [(SHA+"\n").encode(), b" M source"]):
            with patch.dict(os.environ, {"CANDIDATE_SHA": SHA}), \
                 patch.object(rt.ci, "run", side_effect=outputs):
                with self.assertRaises(RuntimeError):
                    rt.candidate()
        self.stamp()
        self.binary.write_bytes(b"changed")
        with patch.object(rt, "candidate", return_value=SHA), patch.object(rt, "planner") as planner:
            with self.assertRaisesRegex(RuntimeError, "STAMP"):
                rt.run_stage({"new_root":self.root})
            planner.assert_not_called()

    def test_compile_stamp_selects_only_unique_test_executable(self):
        message = {"reason":"compiler-artifact","target":{"name":"migration_control"},
                   "profile":{"test":True},"executable":str(self.binary)}
        build = self.harness / "build.jsonl"
        with patch.object(rt, "candidate", return_value=SHA):
            build.write_text(json.dumps(message)+"\n")
            rt.prepare()
            stamp = json.loads((self.harness / "stamp.json").read_text())
            self.assertEqual(stamp["input_sha256"],rt.digest(rt.FIXTURE))
            for records in ([], [message,message], [{**message,"profile":{"test":False}}]):
                build.write_text("\n".join(json.dumps(m) for m in records))
                with self.assertRaisesRegex(RuntimeError,"BINARY"):
                    rt.prepare()

    def test_workflow_preserves_old_phase_order_and_always_cleanup(self):
        workflow = (rt.ROOT / ".github/workflows/install-package-ci.yml").read_text(encoding="utf-8")
        steps = workflow.split("  package:", 1)[1].split("      - ")
        stages = [stage for step in steps for stage in
                  ("setup", "baseline", "fresh", "upgrade", "recovery", "negative", "legacy-roundtrip", "planner", "cleanup")
                  if "ci_rehearsal.py " + stage + "\n" in step]
        self.assertEqual(stages, ["setup", "baseline", "fresh", "upgrade", "recovery", "negative",
                                  "legacy-roundtrip", "planner", "cleanup"])
        prepare = next(i for i,s in enumerate(steps) if "legacy_roundtrip.py prepare" in s)
        setup = next(i for i,s in enumerate(steps) if "ci_rehearsal.py setup" in s)
        self.assertLess(prepare, setup)
        self.assertIn("--locked --offline -j2", steps[prepare])
        self.assertIn("--no-run --message-format=json", steps[prepare])
        cleanup = next(s for s in steps if "legacy_roundtrip.py cleanup" in s)
        self.assertIn("if: always()", cleanup)
        self.assertIn("55s", cleanup)

    def test_real_entry_dispatches_new_stage_and_redacts_every_failure(self):
        state = self.root / "state.json"
        state.write_text(json.dumps({"new_root":str(self.root)}))
        tree = ast.parse(Path(rt.ci.__file__).read_text(encoding="utf-8"))
        entry = compile(ast.Module(body=[tree.body[-1]],type_ignores=[]),rt.ci.__file__,"exec")
        for error in (None, RuntimeError("must-never-escape"), ValueError("must-never-escape")):
            namespace = dict(vars(rt.ci), __name__="__main__", STATE=state)
            out, err = io.StringIO(), io.StringIO()
            with patch.dict(os.environ,{"GITHUB_ACTIONS":"true","PACKAGE_PRIVATE_CI":"1"}), \
                 patch.object(sys,"argv",["ci_rehearsal.py","legacy-roundtrip"]), \
                 patch.object(rt.ci.signal,"signal"), \
                 patch.object(rt,"run_stage",side_effect=error) as run, \
                 redirect_stdout(out),redirect_stderr(err):
                if error:
                    with self.assertRaises(SystemExit) as stopped:
                        exec(entry,namespace)
                    self.assertEqual(stopped.exception.code,1)
                    self.assertEqual(err.getvalue(),"INSTALLATION_STAGE_FAILED:legacy-roundtrip:LEGACY_ROUNDTRIP_STAGE_FAILED\n")
                else:
                    exec(entry,namespace)
                    self.assertEqual(err.getvalue(),"")
                run.assert_called_once_with({"new_root":str(self.root)})
                self.assertEqual(out.getvalue(),"")
        for actions,private in (("","1"),("true",""),("false","1")):
            with patch.dict(os.environ,{"GITHUB_ACTIONS":actions,"PACKAGE_PRIVATE_CI":private}), \
                 patch.object(sys,"argv",["ci_rehearsal.py","legacy-roundtrip"]), \
                 patch.object(rt,"run_stage") as run:
                with self.assertRaises(RuntimeError):
                    exec(entry,dict(vars(rt.ci),__name__="__main__",STATE=state))
                run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
