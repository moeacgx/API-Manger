"""初始化 PTY 的固定错误分类与输出尾部回归；不启动产品进程或数据库。"""

import ast
from contextlib import redirect_stderr
import io
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import ci_rehearsal as rehearsal


class InitializationDiagnosticsTest(unittest.TestCase):
    def test_actual_initialize_raises_typed_diagnostic_for_both_modes(self):
        for success, mode in ((True, 'first'), (False, 'repeat')):
            with patch.dict('sys.modules', {'pty': SimpleNamespace(fork=lambda: (123, 9)),
                                           'termios': SimpleNamespace()}), \
                 patch.object(rehearsal.select, 'select', return_value=([], [], [])), \
                 patch.object(rehearsal.os, 'waitpid', return_value=(123, 256), create=True), \
                 patch.object(rehearsal.os, 'WNOHANG', 1, create=True), \
                 patch.object(rehearsal.os, 'waitstatus_to_exitcode', return_value=1, create=True), \
                 patch.object(rehearsal.os, 'close'), \
                 patch.object(rehearsal.time, 'monotonic', return_value=0):
                with self.assertRaises(rehearsal.InitializationFailure) as caught:
                    rehearsal.initialize('unused', 'unused', 'memory-only', success)
            self.assertEqual(caught.exception.fields[1:3], (mode, 'login_prompt'))
            self.assertIsNotNone(rehearsal.initialization_error_code(caught.exception))

    def test_existing_cli_handler_outputs_typed_fixed_code(self):
        # 只执行源码中原入口异常处理块，绝不执行 CLI、数据库或服务。
        tree = ast.parse(Path(rehearsal.__file__).read_text(encoding='utf-8'))
        handler = next(node for node in tree.body[-1].body if isinstance(node, ast.Try)).handlers[0]
        program = compile(ast.Module(body=handler.body, type_ignores=[]), '<entry-handler>', 'exec')
        for phase, mode in (('baseline', 'first'), ('fresh', 'repeat')):
            error = rehearsal.InitializationFailure(mode, 'credentials_sent', 1)
            output = io.StringIO()
            exit_mock = Mock()
            namespace = {**vars(rehearsal), 'error': error, 'args': SimpleNamespace(stage=phase),
                         'sys': SimpleNamespace(stderr=output, exit=exit_mock)}
            with redirect_stderr(output):
                exec(program, namespace)
            self.assertEqual(output.getvalue(),
                             'INSTALLATION_STAGE_FAILED:' + phase + ':' + str(error) + '\n')
            exit_mock.assert_called_once_with(1)

    def test_success_and_repeat_rejection_have_distinct_expected_outcomes(self):
        self.assertIsNone(rehearsal.initialization_failure(
            "first", "credentials_sent", 0, expected_output_seen=True))
        self.assertIsNone(rehearsal.initialization_failure(
            "repeat", "credentials_sent", 1, expected_output_seen=True))

    def test_mode_stage_and_child_exit_class_are_fixed_and_distinct(self):
        cases = [
            ("first", "login_prompt", 1, {}, "INIT_FAILED:first:login_prompt:unexpected_failure:prompt_incomplete"),
            ("repeat", "password_prompt", 1, {}, "INIT_FAILED:repeat:password_prompt:expected_rejection:prompt_incomplete"),
            ("first", "credentials_sent", 1, {}, "INIT_FAILED:first:credentials_sent:unexpected_failure:first_init_not_successful"),
            ("repeat", "credentials_sent", 0, {}, "INIT_FAILED:repeat:credentials_sent:unexpected_success:repeat_init_not_rejected"),
            ("first", "confirmation_prompt", None, {"timed_out": True}, "INIT_FAILED:first:confirmation_prompt:timeout:first_init_not_successful"),
            ("repeat", "credentials_sent", -9, {}, "INIT_FAILED:repeat:credentials_sent:signaled:repeat_init_not_rejected"),
            ("first", "credentials_sent", 0, {"secret_echoed": True}, "INIT_FAILED:first:credentials_sent:success:secret_echoed"),
        ]
        for mode, stage, status, kwargs, expected in cases:
            with self.subTest(mode=mode, stage=stage, status=status):
                self.assertEqual(rehearsal.initialization_failure(mode, stage, status, **kwargs), expected)

    def test_missing_success_or_duplicate_message_is_not_accepted(self):
        self.assertEqual(rehearsal.initialization_failure("first", "credentials_sent", 0),
                         "INIT_FAILED:first:credentials_sent:success:success_message_missing")
        self.assertEqual(rehearsal.initialization_failure("repeat", "credentials_sent", 1),
                         "INIT_FAILED:repeat:credentials_sent:expected_rejection:rejection_message_missing")

    def test_child_output_tail_is_drained_without_printing_or_echoing_it(self):
        chunks = iter(["首个管理员初始化完成\r\n".encode("utf-8")])
        with patch.object(rehearsal.select, "select", side_effect=[([9], [], []), ([], [], [])]), \
             patch.object(rehearsal.os, "read", side_effect=lambda fd, size: next(chunks)):
            transcript = rehearsal.drain_pty(9, b"prompt")
        self.assertEqual(transcript, b"prompt" + "首个管理员初始化完成\r\n".encode("utf-8"))

    def test_pty_eof_during_tail_drain_is_bounded(self):
        with patch.object(rehearsal.select, "select", return_value=([9], [], [])), \
             patch.object(rehearsal.os, "read", side_effect=OSError("synthetic PTY EOF")):
            self.assertEqual(rehearsal.drain_pty(9, b"fixed prefix"), b"fixed prefix")

    def test_no_classification_contains_account_url_or_secret_data(self):
        secret = "synthetic-credential-value"
        result = rehearsal.initialization_failure("first", "credentials_sent", 0, secret_echoed=True)
        self.assertEqual(result, "INIT_FAILED:first:credentials_sent:success:secret_echoed")
        self.assertNotIn(secret, result)
        self.assertNotIn("package_admin", result)
        self.assertNotIn("postgres://", result)


if __name__ == "__main__":
    unittest.main()
