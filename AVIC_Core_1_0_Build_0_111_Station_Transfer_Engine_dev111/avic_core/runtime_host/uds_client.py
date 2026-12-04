"""Python client for the AVIC Runtime Host Control API.

This client is an explicit engineering/control-plane integration. It does not
start the Runtime Host, own Worker processes, or carry Point/Signal Data Plane
traffic. The first implementation uses one Linux AF_UNIX connection per call.
"""

from __future__ import annotations

import json
import socket
import struct
import sys
import time
from pathlib import Path
from typing import Any
from uuid import uuid4


HOST_CONTROL_CONTRACT = "avic.runtime.host"
HOST_CONTROL_VERSION = 1
MAX_HOST_CONTROL_FRAME_BYTES = 64 * 1024
DEFAULT_TIMEOUT_SECONDS = 5.0
MAX_TIMEOUT_SECONDS = 30.0


class HostControlClientError(RuntimeError):
    """Base error for local Runtime Host communication."""


class HostControlProtocolError(HostControlClientError):
    """The peer returned an invalid or incompatible Host Control frame."""


class HostControlRemoteError(HostControlClientError):
    """The Host returned a structured error response."""

    def __init__(self, code: str):
        self.code = code
        super().__init__(f"Runtime Host request failed: {code}")


class UnixHostControlClient:
    """Small synchronous client for the Linux Unix Domain Socket endpoint.

    A new connection is opened for each request. Read operations use v1; DriverInstance mutations use v2:
    ping, list_workers and worker_status. No automatic retry is performed:
    callers must decide whether and when to reconnect after a transport error.
    """

    def __init__(
        self,
        socket_path: str | Path,
        *,
        timeout: float = DEFAULT_TIMEOUT_SECONDS,
    ) -> None:
        self.socket_path = Path(socket_path).expanduser()
        if not self.socket_path.is_absolute():
            raise ValueError("socket_path must be absolute")
        if not isinstance(timeout, (int, float)) or isinstance(timeout, bool):
            raise TypeError("timeout must be a number")
        if not 0 < float(timeout) <= MAX_TIMEOUT_SECONDS:
            raise ValueError("timeout must be in range (0, 30] seconds")
        self.timeout = float(timeout)

    def ping(self) -> dict[str, Any]:
        result = self._request("ping", {})
        if not isinstance(result, dict):
            raise HostControlProtocolError("ping result must be an object")
        return result

    def list_workers(self) -> list[dict[str, Any]]:
        result = self._request("list_workers", {})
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

    def _request(self, operation: str, payload: dict[str, Any], *, version: int = 1) -> Any:
        if sys.platform != "linux" or not hasattr(socket, "AF_UNIX"):
            raise NotImplementedError("This Host Control transport is available only on Linux")

        request_id = uuid4().hex
        envelope = {
            "contract": HOST_CONTROL_CONTRACT,
            "version": version,
            "request_id": request_id,
            "operation": operation,
            "payload": payload,
        }
        body = json.dumps(envelope, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode("utf-8")
        if not 0 < len(body) <= MAX_HOST_CONTROL_FRAME_BYTES:
            raise HostControlProtocolError("request body is outside Host Control bounds")

        frame = struct.pack("!I", len(body)) + body
        deadline = time.monotonic() + self.timeout
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                connection.settimeout(self.timeout)
                connection.connect(str(self.socket_path))
                _set_remaining_timeout(connection, deadline)
                connection.sendall(frame)
                header = _recv_exact(connection, 4, deadline)
                response_length = struct.unpack("!I", header)[0]
                if not 0 < response_length <= MAX_HOST_CONTROL_FRAME_BYTES:
                    raise HostControlProtocolError("response length is outside Host Control v1 bounds")
                response_body = _recv_exact(connection, response_length, deadline)
        except (OSError, TimeoutError) as error:
            raise HostControlClientError(f"Runtime Host transport failed: {error}") from error

        try:
            response = json.loads(response_body.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise HostControlProtocolError("response is not valid UTF-8 JSON") from error
        return _validate_response(response, request_id, version)



def _validate_driver_instance_scope(scope: dict[str, Any]) -> dict[str, str]:
    required = {"installation_id", "project_id", "station_id", "driver_instance_id"}
    if not isinstance(scope, dict) or set(scope) != required:
        raise ValueError("scope must contain exactly installation_id, project_id, station_id and driver_instance_id")
    normalized: dict[str, str] = {}
    for key, value in scope.items():
        if not isinstance(value, str) or not value.strip() or len(value) > 128:
            raise ValueError(f"{key} must be 1..128 printable characters")
        if any(ord(char) < 32 or ord(char) == 127 for char in value):
            raise ValueError(f"{key} must be 1..128 printable characters")
        normalized[key] = value
    return normalized


def _expect_result_object(result: Any, operation: str) -> dict[str, Any]:
    if not isinstance(result, dict):
        raise HostControlProtocolError(f"{operation} result must be an object")
    return result


def _validate_worker_id(worker_id: str) -> None:
    if (
        not isinstance(worker_id, str)
        or not worker_id.strip()
        or len(worker_id) > 128
        or any(ord(char) < 32 or ord(char) == 127 for char in worker_id)
    ):
        raise ValueError("worker_id must be 1..128 printable characters")


def _set_remaining_timeout(connection: socket.socket, deadline: float) -> None:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("Runtime Host request deadline exceeded")
    connection.settimeout(remaining)


def _recv_exact(connection: socket.socket, length: int, deadline: float) -> bytes:
    chunks = bytearray()
    while len(chunks) < length:
        _set_remaining_timeout(connection, deadline)
        chunk = connection.recv(length - len(chunks))
        if not chunk:
            raise HostControlProtocolError("peer closed the connection before the complete frame arrived")
        chunks.extend(chunk)
    return bytes(chunks)


def _validate_response(response: Any, request_id: str, expected_version: int = 1) -> Any:
    if not isinstance(response, dict):
        raise HostControlProtocolError("response envelope must be an object")
    if (
        response.get("contract") != HOST_CONTROL_CONTRACT
        or type(response.get("version")) is not int
        or response.get("version") != expected_version
        or response.get("request_id") != request_id
        or type(response.get("ok")) is not bool
    ):
        raise HostControlProtocolError("response contract, version, request ID or status is invalid")

    if response["ok"] is True:
        if set(response) != {"contract", "version", "request_id", "ok", "result"}:
            raise HostControlProtocolError("successful response has unknown or missing fields")
        return response["result"]

    if set(response) != {"contract", "version", "request_id", "ok", "error"}:
        raise HostControlProtocolError("error response has unknown or missing fields")
    error = response["error"]
    if not isinstance(error, dict) or set(error) != {"code"} or not isinstance(error.get("code"), str):
        raise HostControlProtocolError("error response code is invalid")
    raise HostControlRemoteError(error["code"])
