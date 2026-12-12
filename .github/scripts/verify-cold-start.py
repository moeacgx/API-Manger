#!/usr/bin/env python3
"""仅在 default 隔离 CI 中核对真实二进制的冷启动、恢复和退出。"""

import asyncio
import contextlib
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
from urllib.parse import unquote_to_bytes


class Rejected(Exception):
    """拒绝时不携带 URL、环境、响应或底层异常文本。"""


def require(condition):
    if not condition:
        raise Rejected


def database_address(raw):
    # 仅接受既有 default 作业的独立用户/库及字面回环 TCP 地址。
    # 完整匹配排除 query、fragment、多主机、socket、主机覆盖及空白。
    require(isinstance(raw, str) and len(raw) <= 4096)
    match = re.fullmatch(
        r"(?P<prefix>postgres(?:ql)?://api_manger_dev:"
        r"(?:[A-Za-z0-9._~!$&'()*+,;=:\-]|%[0-9A-Fa-f]{2})+@)"
        r"(?P<host>127\.0\.0\.1|\[::1\]):"
        r"(?P<port>[1-9][0-9]{0,4})(?P<path>/api_manger_dev)",
        raw,
    )
    require(match is not None)
    port = int(match["port"])
    require(1 <= port <= 65535)
    decoded = unquote_to_bytes(match["prefix"])
    require(not any(byte < 32 or byte == 127 for byte in decoded))
    return match, match["host"].strip("[]"), port


def proxy_url(match, port):
    require(1 <= port <= 65535)
    # 保留协议、用户信息、主机及库名字节，仅替换经过核对的端口。
    return f'{match["prefix"]}{match["host"]}:{port}{match["path"]}'


def check_environment():
    require(sys.platform == "linux")
    require(os.environ.get("CI") == "true")
    require(os.environ.get("GITHUB_ACTIONS") == "true")
    require(os.environ.get("RUNNER_OS") == "Linux")
    require(os.environ.get("GITHUB_JOB") == "tests")
    return database_address(os.environ.get("DATABASE_URL"))


def reserve_port(host):
    family = socket.AF_INET6 if host == "::1" else socket.AF_INET
    owned = socket.socket(family, socket.SOCK_STREAM)
    try:
        owned.bind((host, 0))
        port = owned.getsockname()[1]
        require(port not in (5432, 8080))
        return owned, port
    except BaseException:
        owned.close()
        raise


class DatabaseProxy:
    def __init__(self, host, port, deadline):
        self.host, self.port, self.deadline = host, port, deadline
        self.server = None
        self.enabled = False
        self.rejected = asyncio.Event()
        self.connections = 0
        self.sent = 0
        self.received = 0
        self.failed = False
        self.tasks = set()
        self.writers = set()

    async def start(self):
        owned, port = reserve_port(self.host)
        try:
            require(port != self.port)
            self.server = await asyncio.start_server(
                self.accept, sock=owned, limit=65536
            )
        except BaseException:
            owned.close()
            raise
        return port

    def accept(self, reader, writer):
        if not self.enabled:
            # 观测到真实 API 的连接尝试后立即断接，绝不连接 PostgreSQL。
            writer.transport.abort()
            self.rejected.set()
            return
        if self.failed or len(self.tasks) >= 16:
            self.failed = True
            writer.transport.abort()
            return
        self.writers.add(writer)
        task = asyncio.create_task(self.forward(reader, writer))
        self.tasks.add(task)
        task.add_done_callback(self.tasks.discard)

    async def copy(self, reader, writer, upstream):
        loop = asyncio.get_running_loop()
        while True:
            # 读写各有局部上限，外层还有全阶段绝对截止；不解析或保存 PG 字节。
            async with asyncio.timeout_at(min(self.deadline, loop.time() + 10)):
                data = await reader.read(65536)
            if not data:
                return
            writer.write(data)
            async with asyncio.timeout_at(min(self.deadline, loop.time() + 2)):
                await writer.drain()
            if upstream:
                self.sent += len(data)
            else:
                self.received += len(data)

    async def forward(self, reader, writer):
        upstream_writer = None
        pumps = []
        try:
            loop = asyncio.get_running_loop()
            async with asyncio.timeout_at(min(self.deadline, loop.time() + 2)):
                upstream_reader, upstream_writer = await asyncio.open_connection(
                    self.host, self.port, limit=65536
                )
            self.writers.add(upstream_writer)
            self.connections += 1
            pumps = [
                asyncio.create_task(self.copy(reader, upstream_writer, True)),
                asyncio.create_task(self.copy(upstream_reader, writer, False)),
            ]
            await asyncio.wait(pumps, return_when=asyncio.FIRST_COMPLETED)
        except (OSError, TimeoutError):
            # 数据库尚未恢复时允许 API 自己的有界激活重试，验证总预算不延长。
            pass
        except asyncio.CancelledError:
            raise
        except Exception:
            self.failed = True
        finally:
            for pump in pumps:
                pump.cancel()
            results = await asyncio.gather(*pumps, return_exceptions=True)
            for result in results:
                if isinstance(result, BaseException) and not isinstance(
                    result, (OSError, TimeoutError, asyncio.CancelledError)
                ):
                    self.failed = True
            for stream in (writer, upstream_writer):
                if stream is not None:
                    stream.transport.abort()
                    self.writers.discard(stream)

    async def close(self):
        self.enabled = False
        if self.server is not None:
            self.server.close()
            await self.server.wait_closed()
        for writer in tuple(self.writers):
            writer.transport.abort()
        pending = tuple(self.tasks)
        for task in pending:
            task.cancel()
        await asyncio.gather(*pending, return_exceptions=True)
        require(not self.writers)


async def http_get(port, path, deadline):
    loop = asyncio.get_running_loop()
    writer = None
    # 整个 HTTP 响应共享一个绝对截止，不能靠分段慢读延长时间。
    try:
        async with asyncio.timeout_at(min(deadline, loop.time() + 3)):
            reader, writer = await asyncio.open_connection(
                "127.0.0.1", port, limit=8192
            )
            request = (
                f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                "Connection: close\r\n\r\n"
            )
            writer.write(request.encode("ascii"))
            await writer.drain()
            head = await reader.readuntil(b"\r\n\r\n")
            require(len(head) <= 8192)
            lines = head.split(b"\r\n")
            status = lines[0].split(b" ")
            require(len(status) >= 2 and status[0] == b"HTTP/1.1")
            require(status[1] in (b"200", b"401", b"503"))
            headers = {}
            for line in lines[1:-2]:
                name, separator, value = line.partition(b":")
                require(separator and name and name.lower() not in headers)
                headers[name.lower()] = value.strip()
            require(b"set-cookie" not in headers)
            require(b"transfer-encoding" not in headers)
            length = headers.get(b"content-length", b"")
            require(length.isdigit() and len(length) <= 4 and int(length) <= 1024)
            body = await reader.readexactly(int(length))
            require(await reader.read(1) == b"")
            return int(status[1]), headers, body
    finally:
        if writer is not None:
            writer.transport.abort()


def expect_json(response, status, body, no_store=False):
    actual, headers, received = response
    require(actual == status and received == body)
    require(headers.get(b"content-type") == b"application/json")
    if no_store:
        require(headers.get(b"cache-control") == b"no-store")


async def pause(deadline):
    remaining = deadline - asyncio.get_running_loop().time()
    require(remaining > 0)
    await asyncio.sleep(min(0.05, remaining))


async def wait_exit(process, deadline):
    while process.poll() is None:
        await pause(deadline)
    return process.returncode


class Verification:
    def __init__(self, deadline):
        self.deadline = deadline
        self.process = None
        self.proxy = None
        self.reservation = None
        self.directory = None
        self.stage = "隔离环境与配置检查"

    def alive(self):
        require(self.process is not None and self.process.poll() is None)
        require(not self.proxy.failed)

    async def run(self):
        match, host, port = check_environment()
        root = Path(__file__).resolve().parents[2]
        binary = root / "target" / "debug" / "api-server"
        require(binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK))
        require(binary.resolve().is_relative_to(root))
        temp_root = root / ".tmp"
        require(not temp_root.is_symlink())
        temp_root.mkdir(exist_ok=True)
        self.directory = Path(tempfile.mkdtemp(prefix="cold-start-ci-", dir=temp_root))
        page = ("<!doctype html><title>本地冷启动验证</title>" + secrets.token_hex(16)).encode()
        (self.directory / "index.html").write_bytes(page)
        self.proxy = DatabaseProxy(host, port, self.deadline)
        proxy_port = await self.proxy.start()
        self.reservation, http_port = reserve_port("127.0.0.1")
        require(http_port not in (port, proxy_port))
        # 只给子进程传必需配置；不继承来源、PAT、凭据、代理或其他产品开关。
        environment = {
            "DATABASE_URL": proxy_url(match, proxy_port),
            "HTTP_ADDR": f"127.0.0.1:{http_port}",
            "AUTH_ORIGIN": f"http://127.0.0.1:{http_port}",
            "AUTH_INSECURE_LOOPBACK": "1",
            "ADMIN_WEB_ROOT": str(self.directory),
            "RUST_BACKTRACE": "0",
        }
        self.stage = "真实进程启动与拒绝连接"
        # 应用不能继承监听 fd；释放预留后若端口被抢占，进程退出/页面身份核验会失败。
        self.reservation.close()
        self.reservation = None
        self.process = subprocess.Popen(
            [str(binary)], cwd=root, env=environment, close_fds=True,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        del environment
        while not self.proxy.rejected.is_set():
            self.alive()
            await pause(self.deadline)
        require(self.proxy.connections == 0 and self.proxy.sent == 0)
        print("已确认：真实数据库连接尝试被隔离代理拒绝", flush=True)
        self.stage = "冷启动存活、静态页面与未就绪门禁"
        while True:
            self.alive()
            try:
                live = await http_get(http_port, "/api/v1/health/live", self.deadline)
                break
            except ConnectionRefusedError:
                await pause(self.deadline)
        expect_json(live, 200, b'{"status":"live"}')
        status, headers, body = await http_get(http_port, "/", self.deadline)
        require(status == 200 and body == page)
        require(headers.get(b"content-type") == b"text/html; charset=utf-8")
        expect_json(await http_get(http_port, "/api/v1/health/ready", self.deadline),
                    503, b'{"status":"not_ready"}', True)
        expect_json(await http_get(http_port, "/api/v1/auth/session", self.deadline),
                    503, b'{"status":"unavailable"}', True)
        self.alive()
        print("已确认：冷启动存活与页面为 200，就绪与会话为固定 503", flush=True)
        self.stage = "同一进程恢复真实数据库与会话门禁"
        self.proxy.enabled = True
        while True:
            self.alive()
            ready = await http_get(http_port, "/api/v1/health/ready", self.deadline)
            if ready[0] == 200:
                expect_json(ready, 200, b'{"status":"ready"}')
                break
            expect_json(ready, 503, b'{"status":"not_ready"}')
            await pause(self.deadline)
        require(self.proxy.connections > 0 and self.proxy.sent > 0 and self.proxy.received > 0)
        expect_json(await http_get(http_port, "/api/v1/health/live", self.deadline),
                    200, b'{"status":"live"}')
        expect_json(await http_get(http_port, "/api/v1/auth/session", self.deadline),
                    401, b'{"status":"unauthenticated"}', True)
        self.alive()
        print("已确认：原进程恢复就绪 200，无 Cookie 会话为固定 401", flush=True)
        self.stage = "原进程 SIGTERM 正常退出"
        self.process.send_signal(signal.SIGTERM)
        exit_deadline = min(self.deadline, asyncio.get_running_loop().time() + 7)
        require(await wait_exit(self.process, exit_deadline) == 0)
        print("已确认：原进程 SIGTERM 后返回零", flush=True)

    async def cleanup(self, deadline):
        try:
            if self.reservation is not None:
                self.reservation.close()
            if self.process is not None and self.process.poll() is None:
                with contextlib.suppress(ProcessLookupError):
                    self.process.terminate()
                try:
                    await wait_exit(self.process, min(deadline, asyncio.get_running_loop().time() + 1))
                except Rejected:
                    with contextlib.suppress(ProcessLookupError):
                        self.process.kill()
                    await wait_exit(self.process, min(deadline, asyncio.get_running_loop().time() + 1))
        finally:
            # 进程清理失败也继续关闭代理及专属目录；不让前一个异常跳过其余清理。
            try:
                if self.proxy is not None:
                    async with asyncio.timeout_at(deadline):
                        await self.proxy.close()
            finally:
                if self.directory is not None:
                    # 只删除本实例 mkdtemp 返回的专属目录，不遍历清理其他任务。
                    shutil.rmtree(self.directory)
                    require(not self.directory.exists())


async def main():
    loop = asyncio.get_running_loop()
    start = loop.time()
    verification = Verification(start + 48)
    task = asyncio.current_task()
    interrupted = False
    unexpected = False
    cleaning = False

    def interrupt():
        nonlocal interrupted
        if not interrupted:
            interrupted = True
            if not cleaning:
                task.cancel()

    def unexpected_error(_loop, _context):
        nonlocal unexpected
        unexpected = True
        interrupt()

    loop.set_exception_handler(unexpected_error)
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, interrupt)
    success = False
    try:
        async with asyncio.timeout_at(verification.deadline):
            await verification.run()
        success = not unexpected and not interrupted
    except (Exception, asyncio.CancelledError):
        # 不输出异常文本/回包/堆栈。只有固定阶段义项可以出现在 CI 日志。
        print("验证失败：" + verification.stage, flush=True)
    finally:
        cleaning = True
        try:
            async with asyncio.timeout_at(min(start + 53, loop.time() + 5)):
                await verification.cleanup(min(start + 53, loop.time() + 5))
            print("已清理：验证进程、代理连接与合成页面", flush=True)
        except (Exception, asyncio.CancelledError):
            # 留给工作流的 TERM/KILL 进程组上限兜底；清理失败决不放行。
            if verification.process is not None and verification.process.poll() is None:
                with contextlib.suppress(ProcessLookupError):
                    verification.process.kill()
            success = False
            print("验证失败：专属资源清理未完成", flush=True)
        for sig in (signal.SIGTERM, signal.SIGINT):
            loop.remove_signal_handler(sig)
    success = success and not interrupted and not unexpected
    if success:
        print("验证通过：冷启动、同进程 PostgreSQL 恢复与退出", flush=True)
    return 0 if success else 1


if __name__ == "__main__":
    try:
        result = asyncio.run(main())
    except BaseException:
        print("验证失败：运行环境或执行边界", flush=True)
        result = 1
    sys.exit(result)
