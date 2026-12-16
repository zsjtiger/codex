"""Run with python -m unittest discover -s tools after installing Worker dependencies."""
import asyncio
import json
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch
from uuid import uuid4

import execution_worker as worker


class SandboxTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.args = SimpleNamespace(
            pool=uuid4(), name="alpha", memory="1g", cpus=1, network="none",
            codex="/opt/codex/bin/codex", config=None, image="worker", legacy=False, volume_driver=None,
        )

    def volume(self, scope):
        return next(s for s in worker.docker_command(self.args, scope)
                    if s.startswith("type=volume,"))

    def test_private_volume_driver_is_stable_across_workers(self):
        scope = (uuid4(), uuid4())
        self.args.volume_driver = "shared:1"
        original = self.volume(scope)
        self.assertTrue(original.endswith(",volume-driver=shared:1"))
        self.args.name = "beta"
        self.assertEqual(original, self.volume(scope))
        with self.assertRaises(ValueError):
            self.volume(None)
        self.args.volume_driver = "invalid,option"
        with self.assertRaises(ValueError):
            self.volume(scope)

    def test_metrics_fit_websocket_ping(self):
        sample = worker.host_sample()
        self.assertLessEqual(len(sample), 125)
        self.assertTrue(sample.startswith(b"bz1:"))
        cores, load, total, available, disk = json.loads(sample[4:])
        self.assertGreater(cores, 0)
        self.assertGreaterEqual(load, 0)
        self.assertGreaterEqual(total, available)
        self.assertGreaterEqual(disk, 0)

    def test_workspace_identity(self):
        owner, thread = uuid4(), uuid4()
        original = self.volume((owner, thread))
        self.assertNotEqual(original, self.volume(None))
        self.assertNotEqual(original, self.volume((uuid4(), thread)))
        self.assertNotEqual(original, self.volume((owner, uuid4())))
        self.assertEqual(original, self.volume((owner, thread)))
        self.args.pool = uuid4()
        self.assertNotEqual(original, self.volume((owner, thread)))

    async def test_idle_and_invalid_assignment_do_not_launch(self):
        ws = AsyncMock()
        received = asyncio.Event()

        async def invalid():
            await received.wait()
            return json.dumps({"owner": "../invalid", "thread": str(uuid4())})

        ws.recv.side_effect = invalid
        with patch("execution_worker.asyncio.create_subprocess_exec") as launch:
            task = asyncio.create_task(worker.bridge(ws, self.args))
            await asyncio.sleep(0)
            launch.assert_not_called()
            received.set()
            with self.assertRaises(ValueError):
                await task
            launch.assert_not_called()
