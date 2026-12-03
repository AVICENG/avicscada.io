"""Read-only Python client for the local AVIC Runtime Host Control API v1.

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

    A new connection is opened for each request. The API is read-only in v1:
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
        """Ask the trusted Host registry to start one registered Worker ID."""
        _validate_worker_id(worker_id)
        result = self._request("start_worker", {"worker_id": worker_id}, version=2)
        if not isinstance(result, dict):
            raise HostControlProtocolError("start_worker result must be an object")
        return result

    def stop_worker(self, worker_id: str) -> dict[str, Any]:
        """Stop one Worker owned by Runtime Host; never launches a local process."""
        _validate_worker_id(worker_id)
        result = self._request("stop_worker", {"worker_id": worker_id}, version=2)
        if not isinstance(result, dict):
            raise HostControlProtocolError("stop_worker result must be an object")
        return result

    def register_driver_instance(self, descriptor: dict[str, Any]) -> dict[str, Any]:
        """Register a scoped instance against the Host's immutable trusted profile.

        The descriptor contains identity, generation and protocol config only;
        executable paths, arguments and process policy are never caller inputs.
        """
        _validate_driver_instance_descriptor(descriptor)
        result = self._request(
            "register_driver_instance", {"descriptor": descriptor}, version=2
        )
        if not isinstance(result, dict):
            raise HostControlProtocolError("register_driver_instance result must be an object")
        return result

    def start_driver_instance(
        self,
        *,
        installation_id: str,
        project_id: str,
        station_id: str,
        driver_instance_id: str,
    ) -> dict[str, Any]:
        """Request Host-owned start for an already registered instance.

        The Host may reject the operation until verified lifecycle admission is
        enabled; this client never falls back to launching a local process.
        """
        scope = {
            "installation_id": installation_id,
            "project_id": project_id,
            "station_id": station_id,
            "driver_instance_id": driver_instance_id,
        }
        for key, value in scope.items():
            _validate_identifier(value, key)
        result = self._request("start_driver_instance", scope, version=2)
        if not isinstance(result, dict):
            raise HostControlProtocolError("start_driver_instance result must be an object")
        return result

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


def _validate_identifier(value: Any, label: str) -> None:
    if (
        not isinstance(value, str)
        or not value.strip()
        or len(value) > 128
        or any(ord(char) < 33 or ord(char) > 126 for char in value)
    ):
        raise ValueError(f"{label} must be 1..128 printable ASCII characters")


def _validate_driver_instance_descriptor(descriptor: Any) -> None:
    required = {
        "profile_id", "installation_id", "project_id", "station_id",
        "driver_instance_id", "generation", "config_schema_version", "config",
    }
    if not isinstance(descriptor, dict) or set(descriptor) != required:
        raise ValueError("descriptor must contain exactly the Host DriverInstance fields")
    for key in (
        "profile_id", "installation_id", "project_id", "station_id", "driver_instance_id",
    ):
        _validate_identifier(descriptor[key], key)
    generation = descriptor["generation"]
    schema_version = descriptor["config_schema_version"]
    if type(generation) is not int or not 1 <= generation <= 0xFFFFFFFFFFFFFFFF:
        raise ValueError("generation must be a positive unsigned 64-bit integer")
    if type(schema_version) is not int or not 1 <= schema_version <= 0xFFFFFFFF:
        raise ValueError("config_schema_version must be a positive unsigned 32-bit integer")
    if not isinstance(descriptor["config"], dict):
        raise ValueError("config must be an object")
    try:
        encoded = json.dumps(descriptor["config"], ensure_ascii=False, allow_nan=False).encode("utf-8")
    except (TypeError, ValueError) as error:
        raise ValueError("config must contain finite JSON values only") from error
    if len(encoded) > 256 * 1024:
        raise ValueError("config exceeds the Host DriverInstance limit")
    _reject_secret_config_keys(descriptor["config"])


def _reject_secret_config_keys(value: Any, path: str = "config") -> None:
    if isinstance(value, dict):
        forbidden = (
            "password", "passwd", "secret", "token", "apikey", "credential",
            "authorization", "privatekey", "clientkey", "tlskey",
        )
        for key, child in value.items():
            normalized = "".join(char for char in str(key).casefold() if char.isalnum())
            if any(marker in normalized for marker in forbidden):
                raise ValueError(f"secret material is forbidden in DriverInstance config ({path}.{key})")
            _reject_secret_config_keys(child, f"{path}.{key}")
    elif isinstance(value, list):
        for index, child in enumerate(value):
            _reject_secret_config_keys(child, f"{path}[{index}]")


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
