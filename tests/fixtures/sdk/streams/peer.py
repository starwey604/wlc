# SPDX-License-Identifier: Apache-2.0
"""Exercise the compiled C++ and Python SDKs against the same local peer."""
import asyncio
import os
import pty
import select
import socket
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
import threading
import tty
from contextlib import contextmanager

import stream_sdk as sdk

transport, executable = sys.argv[1:]


@contextmanager
def peer():
    stop = threading.Event()
    if transport == "serial":
        master, slave = pty.openpty()
        tty.setraw(slave)
        port = os.ttyname(slave)
        options = sdk.Serial(port)

        def serve():
            while not stop.is_set():
                if select.select([master], [], [], .05)[0]:
                    data = os.read(master, 4096)
                    assert os.write(master, data) == len(data)
    else:
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind(("127.0.0.1", 0))
        port = str(sock.getsockname()[1])
        options = sdk.Udp(sock.getsockname())

        def serve():
            while not stop.is_set():
                if not select.select([sock], [], [], .05)[0]:
                    continue
                data, addr = sock.recvfrom(4096)
                kind, route = data[1], int.from_bytes(data[2:4], "little")
                if kind == 0:  # Echo the ordinary frame unchanged.
                    sock.sendto(data, addr)
                elif kind == 1:  # Echo(Request #2) -> Reply #3, same body.
                    sock.sendto(b"\x57\x02\x03\x00" + data[4:], addr)
                elif kind == 4 and route in (1, 2):
                    sock.sendto(b"\x57\x04\x03\x00" + data[4:], addr)
                    session[:] = [addr, data[4:8]]

    session = []

    def disconnect():
        nonlocal master
        if transport == "serial":
            stop.set()
            thread.join()
            os.close(master)
            master = None
            return
        addr, instance = session
        sock.sendto(b"\x57\x04\x04\x00" + instance + bytes(4), addr)

    thread = threading.Thread(target=serve)
    thread.start()
    try:
        yield options, port, disconnect
    finally:
        stop.set()
        thread.join()
        if transport == "serial":
            os.close(slave)
            if master is not None:
                os.close(master)
        else:
            sock.close()


def expect(error_type, action):
    try:
        action()
    except error_type:
        return
    raise AssertionError(f"expected {error_type}")


def sync_session(options):
    with sdk.Client.connect(options) as client:
        assert client.try_recv_batch() is None
        expect(sdk.RpcTimeoutError, lambda: client.recv_batch(timeout=0))
        client.send_batch(values=[1, 65535])
        assert client.recv_batch() == sdk.Batch((1, 65535))
        expect(ValueError, lambda: client.send_batch(values=[0] * 4))
        client.send_batch_message(sdk.Batch(()))
        assert client.recv_batch() == sdk.Batch(())
        if transport == "udp":
            for i in range(66):
                client.send_batch(values=[i])
                assert client.echo(number=i).number == i
            assert client.recv_batch_dropped() == 2
            client.close()
            assert [client.recv_batch().values for _ in range(64)] == [(i,) for i in range(2, 66)]
        else:
            entered = threading.Event()
            def blocked():
                entered.set()
                expect(sdk.ClosedError, lambda: client.recv_batch(timeout=30))
            with ThreadPoolExecutor(max_workers=1) as pool:
                waiting = pool.submit(blocked)
                assert entered.wait(1)
                client.close()
                waiting.result(timeout=1)
        expect(sdk.ClosedError, client.recv_batch)


async def async_session(options, disconnect, remote=True):
    async with sdk.AsyncClient.connect(options) as client:
        iterator = client.iter_batch()
        first = asyncio.create_task(anext(iterator))
        cancelled = asyncio.create_task(client.recv_batch(timeout=None))
        second = asyncio.create_task(client.recv_batch(timeout=None))
        await asyncio.sleep(0)
        cancelled.cancel()
        try:
            await cancelled
        except asyncio.CancelledError:
            pass
        await client.send_batch(values=[1])
        assert await first == sdk.Batch((1,))
        await client.send_batch_message(sdk.Batch((2, 3)))
        assert await second == sdk.Batch((2, 3))
        try:
            await client.recv_batch(timeout=.01)
        except sdk.RpcTimeoutError:
            pass
        else:
            raise AssertionError("missing receive timeout")
        if transport == "udp":
            for i in range(65):
                await client.send_batch(values=[i])
                assert (await client.echo(number=i)).number == i
            assert client.recv_batch_dropped() == 1
            assert [client.try_recv_batch().values for _ in range(64)] == [(i,) for i in range(1, 65)]
        pending = asyncio.create_task(client.recv_batch(timeout=None))
        exhausted = asyncio.create_task(anext(iterator, None))
        await asyncio.sleep(0)
        if remote:
            disconnect()
        else:
            await client.close()
        try:
            await asyncio.wait_for(pending, .75)
        except sdk.ClosedError:
            pass
        else:
            raise AssertionError("receive survived close")
        assert await asyncio.wait_for(exhausted, .75) is None


assert sdk.core_version.startswith("1.")
if transport == "usb_bulk":
    subprocess.run([executable, "-"], check=True, timeout=5)
    for invalid in [dict(vid=0), dict(pid=65536), dict(interface_number=-1),
                    dict(endpoint_in=1), dict(endpoint_out=0), dict(endpoint_out=0x81)]:
        expect(ValueError, lambda: sdk.UsbBulk(**invalid))
    expect(sdk.TransportError, lambda: sdk.Client.connect(sdk.UsbBulk(0xffff, 0xffff, "absent-stream-fixture")))
else:
    if transport == "serial":
        for port, rate in [("", 1), ("nul\0port", 1), ("valid", 0)]:
            expect(ValueError, lambda: sdk.Serial(port, rate))
    with peer() as (_, port, _):
        subprocess.run([executable, port], check=True, timeout=10)
    with peer() as (options, _, _):
        sync_session(options)
    with peer() as (options, _, disconnect):
        asyncio.run(asyncio.wait_for(async_session(options, disconnect), 10))
    if transport == "serial":
        with peer() as (options, _, disconnect):
            asyncio.run(asyncio.wait_for(async_session(options, disconnect, remote=False), 10))
