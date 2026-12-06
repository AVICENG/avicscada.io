"""Authenticated Windows Named Pipe client for AVIC Runtime Host Control."""

from __future__ import annotations

import json
import os
import struct
import time
from typing import Any
from uuid import uuid4

from .uds_client import (
    HOST_CONTROL_CONTRACT,
    MAX_HOST_CONTROL_FRAME_BYTES,
    HostControlClientError,
    HostControlProtocolError,
    _validate_response,
    _validate_worker_id,
    _validate_driver_instance_scope,
    _expect_result_object,
)


class WindowsNamedPipeHostControlClient:
    """Bounded synchronous client; the Host validates the caller TokenUser SID."""

    def __init__(self, pipe_name: str, *, timeout: float = 5.0) -> None:
        if os.name != "nt":
            raise NotImplementedError("Windows Named Pipe transport is available only on Windows")
        if (
            not isinstance(pipe_name, str)
            or not pipe_name.startswith(r"\\.\pipe\avic-runtime-host-")
            or len(pipe_name) > 240
        ):
            raise ValueError("pipe_name must be a local AVIC Runtime Host pipe")
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or not 0.1 <= float(timeout) <= 30.0:
            raise ValueError("timeout must be between 0.1 and 30 seconds")
        self.pipe_name = pipe_name
        self.timeout = float(timeout)

    def ping(self) -> dict[str, Any]:
        result = self._request("ping", {}, version=1)
        if not isinstance(result, dict):
            raise HostControlProtocolError("ping result must be an object")
        return result

    def list_workers(self) -> list[dict[str, Any]]:
        result = self._request("list_workers", {}, version=1)
        if not isinstance(result, list) or any(not isinstance(item, dict) for item in result):
            raise HostControlProtocolError("list_workers result must be an array of objects")
        return result

    def worker_status(self, worker_id: str) -> dict[str, Any]:
        _validate_worker_id(worker_id)
        result = self._request("worker_status", {"worker_id": worker_id}, version=1)
        if not isinstance(result, dict):
            raise HostControlProtocolError("worker_status result must be an object")
        return result


    def start_worker(self, worker_id: str) -> dict[str, Any]:
        _validate_worker_id(worker_id)
        raise HostControlClientError("legacy_worker_id_lifecycle_disabled_use_driver_instance_api")

    def stop_worker(self, worker_id: str) -> dict[str, Any]:
        _validate_worker_id(worker_id)
        raise HostControlClientError("legacy_worker_id_lifecycle_disabled_use_driver_instance_api")

    def register_driver_instance(self, descriptor: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(descriptor, dict):
            raise ValueError("descriptor must be an object")
        return _expect_result_object(
            self._request("register_driver_instance", {"descriptor": descriptor}, version=2),
            "register_driver_instance",
        )

    def provision_driver_instance(
        self, scope: dict[str, Any], *, manifest_id: str, manifest_sha256: str
    ) -> dict[str, Any]:
        normalized = _validate_driver_instance_scope(scope)
        if not isinstance(manifest_id, str) or not manifest_id.strip() or len(manifest_id) > 128:
            raise ValueError("manifest_id must be 1..128 characters")
        if not isinstance(manifest_sha256, str) or len(manifest_sha256) != 64:
            raise ValueError("manifest_sha256 must be a 64-character hexadecimal digest")
        if any(char not in "0123456789abcdefABCDEF" for char in manifest_sha256):
            raise ValueError("manifest_sha256 must be a 64-character hexadecimal digest")
        payload = {**normalized, "manifest_id": manifest_id, "manifest_sha256": manifest_sha256.lower()}
        return _expect_result_object(
            self._request("provision_driver_instance", payload, version=2),
            "provision_driver_instance",
        )

    def start_driver_instance(self, scope: dict[str, Any]) -> dict[str, Any]:
        normalized = _validate_driver_instance_scope(scope)
        return _expect_result_object(
            self._request("start_driver_instance", normalized, version=2),
            "start_driver_instance",
        )

    def stop_driver_instance(self, scope: dict[str, Any]) -> dict[str, Any]:
        normalized = _validate_driver_instance_scope(scope)
        return _expect_result_object(
            self._request("stop_driver_instance", normalized, version=2),
            "stop_driver_instance",
        )

    def _request(self, operation: str, payload: dict[str, Any], *, version: int) -> Any:
        if os.name != "nt":
            raise NotImplementedError("Windows Named Pipe transport is available only on Windows")
        request_id = uuid4().hex
        body = json.dumps(
            {
                "contract": HOST_CONTROL_CONTRACT,
                "version": version,
                "request_id": request_id,
                "operation": operation,
                "payload": payload,
            },
            ensure_ascii=False,
            separators=(",", ":"),
            allow_nan=False,
        ).encode("utf-8")
        if not 0 < len(body) <= MAX_HOST_CONTROL_FRAME_BYTES:
            raise HostControlProtocolError("request body is outside Host Control bounds")
        frame = struct.pack("!I", len(body)) + body
        deadline = time.monotonic() + self.timeout

        try:
            handle = _open_pipe(self.pipe_name, deadline)
            try:
                _write_exact(handle, frame, deadline)
                header = _read_exact(handle, 4, deadline)
                response_length = struct.unpack("!I", header)[0]
                if not 0 < response_length <= MAX_HOST_CONTROL_FRAME_BYTES:
                    raise HostControlProtocolError("response length is outside Host Control bounds")
                response_body = _read_exact(handle, response_length, deadline)
            finally:
                _kernel32().CloseHandle(handle)
        except (OSError, TimeoutError) as error:
            raise HostControlClientError(f"Runtime Host Named Pipe transport failed: {error}") from error

        try:
            response = json.loads(response_body.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise HostControlProtocolError("response is not valid UTF-8 JSON") from error
        return _validate_response(response, request_id, version)


def _kernel32():
    import ctypes

    from ctypes import wintypes

    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CloseHandle.restype = wintypes.BOOL
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    return kernel32


def _open_pipe(pipe_name: str, deadline: float):
    import ctypes
    from ctypes import wintypes

    kernel32 = _kernel32()
    kernel32.CreateFileW.restype = wintypes.HANDLE
    kernel32.CreateFileW.argtypes = [
        wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
        wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE,
    ]
    kernel32.WaitNamedPipeW.restype = wintypes.BOOL
    kernel32.WaitNamedPipeW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD]
    invalid_handle = ctypes.c_void_p(-1).value
    while True:
        handle = kernel32.CreateFileW(
            pipe_name, 0x80000000 | 0x40000000, 0, None, 3, 0x40000000, None
        )
        if handle not in (None, invalid_handle):
            return handle
        error = ctypes.get_last_error()
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("Runtime Host Named Pipe connection deadline exceeded")
        if error not in (2, 231):  # FILE_NOT_FOUND / PIPE_BUSY
            raise OSError(error, "CreateFileW failed for Runtime Host Named Pipe")
        kernel32.WaitNamedPipeW(pipe_name, max(1, min(100, int(remaining * 1000))))


def _transfer(handle, data_or_length, *, write: bool, deadline: float) -> bytes | int:
    import ctypes
    from ctypes import wintypes

    class OVERLAPPED(ctypes.Structure):
        _fields_ = [
            ("Internal", ctypes.c_size_t),
            ("InternalHigh", ctypes.c_size_t),
            ("Offset", wintypes.DWORD),
            ("OffsetHigh", wintypes.DWORD),
            ("hEvent", wintypes.HANDLE),
        ]

    kernel32 = _kernel32()
    kernel32.CreateEventW.restype = wintypes.HANDLE
    kernel32.CreateEventW.argtypes = [wintypes.LPVOID, wintypes.BOOL, wintypes.BOOL, wintypes.LPCWSTR]
    kernel32.ReadFile.restype = wintypes.BOOL
    kernel32.ReadFile.argtypes = [wintypes.HANDLE, wintypes.LPVOID, wintypes.DWORD, wintypes.LPDWORD, ctypes.POINTER(OVERLAPPED)]
    kernel32.WriteFile.restype = wintypes.BOOL
    kernel32.WriteFile.argtypes = [wintypes.HANDLE, wintypes.LPCVOID, wintypes.DWORD, wintypes.LPDWORD, ctypes.POINTER(OVERLAPPED)]
    kernel32.GetOverlappedResult.restype = wintypes.BOOL
    kernel32.GetOverlappedResult.argtypes = [wintypes.HANDLE, ctypes.POINTER(OVERLAPPED), wintypes.LPDWORD, wintypes.BOOL]
    kernel32.WaitForSingleObject.restype = wintypes.DWORD
    kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    kernel32.CancelIoEx.restype = wintypes.BOOL
    kernel32.CancelIoEx.argtypes = [wintypes.HANDLE, ctypes.POINTER(OVERLAPPED)]

    length = len(data_or_length) if write else int(data_or_length)
    buffer = ctypes.create_string_buffer(data_or_length) if write else ctypes.create_string_buffer(length)
    event = kernel32.CreateEventW(None, 1, 0, None)
    if not event:
        raise ctypes.WinError(ctypes.get_last_error())
    overlapped = OVERLAPPED()
    overlapped.hEvent = event
    transferred = wintypes.DWORD()
    try:
        if write:
            ok = kernel32.WriteFile(handle, buffer, length, ctypes.byref(transferred), ctypes.byref(overlapped))
        else:
            ok = kernel32.ReadFile(handle, buffer, length, ctypes.byref(transferred), ctypes.byref(overlapped))
        if not ok:
            error = ctypes.get_last_error()
            if error != 997:  # ERROR_IO_PENDING
                raise ctypes.WinError(error)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                kernel32.CancelIoEx(handle, ctypes.byref(overlapped))
                kernel32.WaitForSingleObject(event, 0xFFFFFFFF)
                raise TimeoutError("Runtime Host Named Pipe I/O deadline exceeded")
            wait = kernel32.WaitForSingleObject(event, max(1, int(remaining * 1000)))
            if wait != 0:  # WAIT_OBJECT_0
                kernel32.CancelIoEx(handle, ctypes.byref(overlapped))
                kernel32.WaitForSingleObject(event, 0xFFFFFFFF)
                raise TimeoutError("Runtime Host Named Pipe I/O deadline exceeded")
            if not kernel32.GetOverlappedResult(handle, ctypes.byref(overlapped), ctypes.byref(transferred), 0):
                raise ctypes.WinError(ctypes.get_last_error())
        if transferred.value == 0:
            raise HostControlProtocolError("Named Pipe closed before completing the frame")
        return transferred.value if write else buffer.raw[: transferred.value]
    finally:
        kernel32.CloseHandle(event)


def _write_exact(handle, data: bytes, deadline: float) -> None:
    offset = 0
    while offset < len(data):
        written = _transfer(handle, data[offset:], write=True, deadline=deadline)
        offset += int(written)


def _read_exact(handle, length: int, deadline: float) -> bytes:
    chunks = bytearray()
    while len(chunks) < length:
        chunk = _transfer(handle, length - len(chunks), write=False, deadline=deadline)
        chunks.extend(chunk)
    return bytes(chunks)
