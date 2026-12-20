"""``computer-use`` provider for Hermes' ``computer_use`` tool.

Bridges Hermes' :class:`tools.computer_use.backend.ComputerUseBackend` onto the
local, no-overlay **computer-use** daemon (``~/Projects/computer-use`` by default)
(unix-socket JSON-RPC, protocol ``computer-use/1``).

Select it with ``computer_use.backend: computer-use`` in ``config.yaml`` (or
``hermes tools`` → Computer Use). Nothing is drawn on the desktop: the daemon
starts its Linux helper with ``CUS_LINUX_WINDOW_CURSOR=disabled`` and there is
no overlay layer.
"""

from __future__ import annotations

from tools.computer_use.backend import ComputerUseBackend, ComputerUseProvider


class LocalComputerUseProvider(ComputerUseProvider):
    name = "computer-use"
    display_name = "Computer Use (local daemon, no-overlay)"

    def create_backend(self, *, permission_mode: str) -> ComputerUseBackend:
        from .cu_backend import LocalComputerUseBackend

        return LocalComputerUseBackend(permission_mode=permission_mode)

    def is_available(self) -> bool:
        """Cheap check: the project tree and a node binary are present."""
        from .cu_backend import project_available

        return project_available()

    def doctor(self):
        from .cu_backend import run_doctor

        return run_doctor()


def register(ctx):
    ctx.register_computer_use_provider(LocalComputerUseProvider())
