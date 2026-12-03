#!/usr/bin/env python3
"""仅供专用 CI 夹具的 psql 桥，不随安装包交付。"""

import os
import re
import sys


CONTAINER = "__CI_CONTAINER__"
PARAMETERS = ("PGHOST", "PGHOSTADDR", "PGPORT", "PGUSER", "PGPASSWORD", "PGDATABASE",
              "PGCONNECT_TIMEOUT", "PGOPTIONS", "PGPASSFILE", "PGSERVICEFILE", "PGSSLMODE")


def command(container, args, env):
    if not re.fullmatch(r"[0-9a-f]{64}", container):
        raise ValueError("BRIDGE_REJECTED")
    if args == ["--version"]:
        return ["docker", "exec", "-i", container, "psql", "--version"]
    if args != ["-X", "-w", "-qAt", "-v", "ON_ERROR_STOP=1"]:
        raise ValueError("BRIDGE_REJECTED")
    fixed = {"PGHOST": "127.0.0.1", "PGHOSTADDR": "127.0.0.1", "PGPORT": "5432",
             "PGUSER": "package_owner", "PGCONNECT_TIMEOUT": "3",
             "PGOPTIONS": "-c statement_timeout=5000 -c lock_timeout=2000",
             "PGPASSFILE": "/dev/null", "PGSERVICEFILE": "/dev/null", "PGSSLMODE": "prefer"}
    if any(env.get(key) != value for key, value in fixed.items()):
        raise ValueError("BRIDGE_REJECTED")
    if env.get("PGDATABASE") not in {"package_old", "package_upgrade", "package_restore", "package_empty", "package_fresh"}:
        raise ValueError("BRIDGE_REJECTED")
    if not re.fullmatch(r"[0-9a-f]{64}", env.get("PGPASSWORD", "")):
        raise ValueError("BRIDGE_REJECTED")
    # docker -e 只带变量名，值由 docker 子进程环境消费，绝不写入 argv。
    return ["docker", "exec", "-i", *[part for key in PARAMETERS for part in ("-e", key)],
            container, "psql", *args]


def main():
    try:
        args = command(CONTAINER, sys.argv[1:], os.environ)
        env = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL", *PARAMETERS) if key in os.environ}
        os.execvpe("docker", args, env)
    except (ValueError, OSError):
        print("DATABASE_CHECK", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
