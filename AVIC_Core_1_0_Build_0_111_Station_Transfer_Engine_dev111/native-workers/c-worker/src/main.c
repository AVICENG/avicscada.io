#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <modbus.h>
#include <stdint.h>
#include <limits.h>
#include <errno.h>
#include <stdio.h>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <winsock2.h>
#else
#include <sys/select.h>
#include <sys/socket.h>
#include <unistd.h>
#endif

#ifdef _WIN32
#include <windows.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#define MAX_FRAME (1024u * 1024u)

typedef struct {
    char installation_id[129], project_id[129], station_id[129];
    char driver_instance_id[129], worker_id[37];
    uint64_t generation;
    uint64_t incoming_sequence;
    uint64_t outgoing_sequence;
    int initialized, configured, started;
    char protocol[32];
    char host[256];
    char serial_port[256];
    char parity;
    char rts_mode[8];
    int port, unit_id, timeout_ms;
    int unit_ids[247];
    size_t unit_id_count;
    int baud_rate, data_bits, stop_bits;
    modbus_t *modbus;
} worker_t;

static int read_exact(FILE *stream, uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fread(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return 1;
}

static int write_exact(FILE *stream, const uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fwrite(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return fflush(stream) == 0;
}

static int read_frame(json_t **out) {
    uint8_t header[4];
    int first = fgetc(stdin);
    if (first == EOF) return feof(stdin) ? 0 : -1;
    header[0] = (uint8_t)first;
    if (!read_exact(stdin, header + 1, 3)) return -1;
    uint32_t length = ((uint32_t)header[0] << 24) | ((uint32_t)header[1] << 16)
                    | ((uint32_t)header[2] << 8) | (uint32_t)header[3];
    if (length == 0 || length > MAX_FRAME) return -1;
    char *body = (char *)malloc((size_t)length);
    if (!body) return -1;
    if (!read_exact(stdin, (uint8_t *)body, length)) { free(body); return -1; }
    json_error_t error;
    *out = json_loadb(body, length, JSON_REJECT_DUPLICATES, &error);
    free(body);
    return *out && json_is_object(*out) ? 1 : -1;
}

static int write_frame(json_t *value) {
    char *body = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!body) return 0;
    size_t length = strlen(body);
    if (length == 0 || length > MAX_FRAME) { free(body); return 0; }
    uint8_t header[4] = {
        (uint8_t)(length >> 24), (uint8_t)(length >> 16),
        (uint8_t)(length >> 8), (uint8_t)length
    };
    int ok = write_exact(stdout, header, sizeof(header))
          && write_exact(stdout, (const uint8_t *)body, length);
    free(body);
    return ok;
}

static int make_uuid(char out[37]) {
#ifdef _WIN32
    UUID id;
    RPC_STATUS status = UuidCreate(&id);
    if (status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) return 0;
    RPC_CSTR text = NULL;
    if (UuidToStringA(&id, &text) != RPC_S_OK || !text) return 0;
    strncpy(out, (const char *)text, 36);
    out[36] = '\0';
    RpcStringFreeA(&text);
#else
    uuid_t id;
    uuid_generate_random(id);
    uuid_unparse_lower(id, out);
#endif
    return 1;
}

static const char *get_string(json_t *object, const char *key) {
    json_t *value = json_object_get(object, key);
    return json_is_string(value) ? json_string_value(value) : NULL;
}
static int get_int(json_t *object, const char *key, json_int_t *out) {
    json_t *value = json_object_get(object, key);
    if (!json_is_integer(value)) return 0;
    *out = json_integer_value(value);
    return 1;
}
static int parse_unit_ids(worker_t *w, json_t *payload, int default_unit_id) {
    json_t *items = json_object_get(payload, "unit_ids");
    w->unit_id_count = 0;
    if (!items) {
        if (default_unit_id < 1 || default_unit_id > 247) return 0;
        w->unit_ids[0] = default_unit_id;
        w->unit_id_count = 1;
        w->unit_id = default_unit_id;
        return 1;
    }
    if (!json_is_array(items)) return 0;
    size_t count = json_array_size(items);
    if (count == 0 || count > 247) return 0;
    for (size_t i = 0; i < count; ++i) {
        json_t *value = json_array_get(items, i);
        if (!json_is_integer(value)) return 0;
        json_int_t unit_id = json_integer_value(value);
        if (unit_id < 1 || unit_id > 247) return 0;
        for (size_t j = 0; j < w->unit_id_count; ++j)
            if (w->unit_ids[j] == (int)unit_id) return 0;
        w->unit_ids[w->unit_id_count++] = (int)unit_id;
    }
    w->unit_id = w->unit_ids[0];
    return 1;
}

static int unit_id_allowed(const worker_t *w, int unit_id) {
    for (size_t i = 0; i < w->unit_id_count; ++i)
        if (w->unit_ids[i] == unit_id) return 1;
    return 0;
}

static int copy_required(char *dst, size_t cap, json_t *object, const char *key) {
    const char *value = get_string(object, key);
    if (!value || !*value || strlen(value) >= cap) return 0;
    memcpy(dst, value, strlen(value) + 1);
    return 1;
}
static int valid_uuid(const char *s) {
    if (!s || strlen(s) != 36) return 0;
    for (int i = 0; i < 36; ++i) {
        if (i == 8 || i == 13 || i == 18 || i == 23) { if (s[i] != '-') return 0; }
        else if (!((s[i] >= '0' && s[i] <= '9') || (s[i] >= 'a' && s[i] <= 'f')
                || (s[i] >= 'A' && s[i] <= 'F'))) return 0;
    }
    return 1;
}

static int contains_secret_key(json_t *value) {
    if (json_is_object(value)) {
        const char *key;
        json_t *child;
        json_object_foreach(value, key, child) {
            char normalized[96];
            size_t n = 0;
            for (const char *p = key; *p && n < sizeof(normalized)-1; ++p)
                if ((*p >= 'A' && *p <= 'Z') || (*p >= 'a' && *p <= 'z'))
                    normalized[n++] = (char)((*p >= 'A' && *p <= 'Z') ? *p + 32 : *p);
            normalized[n] = '\0';
            if (strstr(normalized, "password") || strstr(normalized, "secret")
                || strstr(normalized, "token") || strstr(normalized, "credential")
                || strstr(normalized, "privatekey") || strstr(normalized, "apikey")
                || contains_secret_key(child)) return 1;
        }
    } else if (json_is_array(value)) {
        size_t i; json_t *child;
        json_array_foreach(value, i, child) if (contains_secret_key(child)) return 1;
    }
    return 0;
}

static void close_modbus(worker_t *w) {
    if (w->modbus) { modbus_close(w->modbus); modbus_free(w->modbus); w->modbus = NULL; }
}
#ifdef _WIN32
static int ascii_prefix_equal(const char *value, const char *prefix) {
    while (*prefix) {
        char a = *value++;
        char b = *prefix++;
        if (a >= 'a' && a <= 'z') a = (char)(a - ('a' - 'A'));
        if (b >= 'a' && b <= 'z') b = (char)(b - ('a' - 'A'));
        if (a != b) return 0;
    }
    return 1;
}

/* Canonicalize COM aliases and apply the Win32 device namespace for COM10+. */
static const char *normalize_windows_com_port(const char *port_name,
                                               char *device, size_t device_size) {
    if (!port_name || !*port_name) return port_name;
    const char *name = port_name;
    if (ascii_prefix_equal(name, "\\\\.\\") ) name += 4;
    if (!ascii_prefix_equal(name, "COM")) return port_name;

    const char *digits = name + 3;
    if (!*digits) return port_name;
    unsigned long number = 0;
    for (const char *p = digits; *p; ++p) {
        if (*p < '0' || *p > '9') return port_name;
        unsigned long digit = (unsigned long)(*p - '0');
        if (number > (ULONG_MAX - digit) / 10UL) return port_name;
        number = number * 10UL + digit;
    }
    if (number == 0) return port_name;

    int written;
    if (number >= 10)
        written = snprintf(device, device_size, "\\\\.\\COM%lu", number);
    else
        written = snprintf(device, device_size, "COM%lu", number);
    if (written < 0 || (size_t)written >= device_size) return port_name;
    return device;
}

static int windows_com_port_normalizer_self_test(void) {
    static const struct {
        const char *input;
        const char *expected;
    } cases[] = {
        { "COM1", "COM1" },
        { "com9", "COM9" },
        { "COM10", "\\\\.\\COM10" },
        { "\\\\.\\COM10", "\\\\.\\COM10" },
        { "\\\\.\\com10", "\\\\.\\COM10" },
        { "COM01", "COM1" },
        { "COM0", "COM0" },
        { "COM10X", "COM10X" },
        { "ttyS0", "ttyS0" }
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        char normalized[64] = { 0 };
        const char *actual = normalize_windows_com_port(
            cases[i].input, normalized, sizeof(normalized));
        if (actual == NULL || strcmp(actual, cases[i].expected) != 0) {
            fprintf(stderr, "COM normalizer case %zu failed: input=%s expected=%s actual=%s\n",
                    i + 1u, cases[i].input, cases[i].expected,
                    actual ? actual : "<null>");
            return 1;
        }
    }
    printf("windows_com_port_normalizer=passed cases=%zu\n",
           sizeof(cases) / sizeof(cases[0]));
    return 0;
}
#endif

static int connect_modbus(worker_t *w) {
    if (w->modbus) return 1;
    if (strcmp(w->protocol, "modbus-tcp") == 0) {
        w->modbus = modbus_new_tcp(w->host, w->port);
    } else if (strcmp(w->protocol, "modbus-rtu") == 0) {
        const char *port_name = w->serial_port;
#ifdef _WIN32
        char device[sizeof(w->serial_port) + 16];
        port_name = normalize_windows_com_port(port_name, device, sizeof(device));
#endif
        w->modbus = modbus_new_rtu(port_name, w->baud_rate, w->parity,
                                   w->data_bits, w->stop_bits);
    } else {
        return 0;
    }
    if (!w->modbus) return 0;
    /* Optional wire-level diagnostics are stderr-only; IPC stdout stays framed. */
    const char *debug_enabled = getenv("AVIC_C_MODBUS_DEBUG");
    if (debug_enabled && strcmp(debug_enabled, "1") == 0)
        modbus_set_debug(w->modbus, 1);
    uint32_t sec = (uint32_t)(w->timeout_ms / 1000);
    uint32_t usec = (uint32_t)(w->timeout_ms % 1000) * 1000u;
    if (modbus_set_slave(w->modbus, w->unit_id) == -1
        || modbus_set_response_timeout(w->modbus, sec, usec) == -1) {
        close_modbus(w); return 0;
    }
    if (modbus_connect(w->modbus) == -1) {
        close_modbus(w); return 0;
    }
    /* libmodbus applies RTS through the already-open serial descriptor. */
    if (strcmp(w->protocol, "modbus-rtu") == 0
        && strcmp(w->rts_mode, "none") != 0) {
        int mode = strcmp(w->rts_mode, "up") == 0
            ? MODBUS_RTU_RTS_UP : MODBUS_RTU_RTS_DOWN;
        if (modbus_rtu_set_rts(w->modbus, mode) == -1) {
            close_modbus(w); return 0;
        }
    }
    return 1;
}

static json_t *error_payload(const char *code, const char *message) {
    json_t *p = json_object();
    json_object_set_new(p, "code", json_string(code));
    json_object_set_new(p, "message", json_string(message));
    return p;
}

static json_t *handle_read(worker_t *w, json_t *payload, const char **kind) {
    json_int_t port, unit, timeout, function, address, count;
    const char *protocol = get_string(payload, "protocol");
    if (!protocol || strcmp(protocol, w->protocol) != 0
        || (strcmp(w->protocol, "modbus-tcp") != 0 && strcmp(w->protocol, "modbus-rtu") != 0))
        return error_payload("PROTOCOL_SCOPE_MISMATCH", "Read transport does not match configured Modbus worker");
    if (strcmp(w->protocol, "modbus-tcp") == 0) {
        const char *host = get_string(payload, "host");
        if (!host || strcmp(host, w->host) != 0
            || !get_int(payload, "port", &port) || port != w->port)
            return error_payload("INVALID_READ", "TCP endpoint does not match worker configuration");
    } else {
        const char *serial_port = get_string(payload, "serial_port");
        const char *parity = get_string(payload, "parity");
        const char *rts_mode = get_string(payload, "rts_mode");
        if (!rts_mode) rts_mode = "none";
        if (!serial_port || strcmp(serial_port, w->serial_port) != 0
            || !get_int(payload, "baud_rate", &port) || port != w->baud_rate
            || !parity || parity[0] != w->parity || parity[1] != '\0'
            || !get_int(payload, "data_bits", &port) || port != w->data_bits
            || !get_int(payload, "stop_bits", &port) || port != w->stop_bits
            || !rts_mode || strcmp(rts_mode, w->rts_mode) != 0)
            return error_payload("INVALID_READ", "RTU serial settings do not match worker configuration");
    }
    if (!get_int(payload, "unit_id", &unit)
        || unit < 0 || unit > 247
        || (strcmp(w->protocol, "modbus-tcp") == 0 && unit != w->unit_id)
        || (strcmp(w->protocol, "modbus-rtu") == 0 && !unit_id_allowed(w, (int)unit))
        || !get_int(payload, "timeout_ms", &timeout) || timeout != w->timeout_ms
        || !get_int(payload, "function", &function)
        || !get_int(payload, "address", &address)
        || !get_int(payload, "count", &count))
        return error_payload("INVALID_READ", "Invalid or mismatched Modbus read parameters");
    if (address < 0 || address > 65535 || count < 1
        || function < 1 || function > 4
        || (function <= 2 && count > 2000) || (function >= 3 && count > 125)
        || address + count > 65536)
        return error_payload("READ_OUT_OF_RANGE", "Modbus function/address/count out of range");
    if (!connect_modbus(w)) {
        close_modbus(w); *kind = "read_error";
        return error_payload("CONNECTION_FAILED", "libmodbus connection failed");
    }
    if (modbus_set_slave(w->modbus, (int)unit) == -1) {
        close_modbus(w); *kind = "read_error";
        return error_payload("UNIT_ID_FAILED", "libmodbus could not select requested Unit ID");
    }
    json_t *values = json_array();
    int rc = -1;
    if (function == 1 || function == 2) {
        uint8_t *bits = (uint8_t *)calloc((size_t)count, 1);
        if (bits) {
            rc = function == 1 ? modbus_read_bits(w->modbus, (int)address, (int)count, bits)
                               : modbus_read_input_bits(w->modbus, (int)address, (int)count, bits);
            if (rc == count) for (int i = 0; i < rc; ++i)
                json_array_append_new(values, json_boolean(bits[i] != 0));
            free(bits);
        }
    } else {
        uint16_t *regs = (uint16_t *)calloc((size_t)count, sizeof(uint16_t));
        if (regs) {
            rc = function == 3 ? modbus_read_registers(w->modbus, (int)address, (int)count, regs)
                               : modbus_read_input_registers(w->modbus, (int)address, (int)count, regs);
            if (rc == count) for (int i = 0; i < rc; ++i)
                json_array_append_new(values, json_integer(regs[i]));
            free(regs);
        }
    }
    if (rc != count) {
        int err = errno;
        close_modbus(w);
        json_decref(values);
        char message[256];
        snprintf(message, sizeof(message), "libmodbus read failed (errno=%d)", err);
        *kind = "read_error";
        return error_payload("MODBUS_READ_FAILED", message);
    }
    json_t *result = json_object();
    json_object_set_new(result, "function", json_integer(function));
    json_object_set_new(result, "values", values);
    json_t *response = json_object();
    json_object_set_new(response, "transport_ok", json_true());
    json_object_set_new(response, "result", result);
    *kind = "read_result";
    return response;
}



static uint64_t modbus_monotonic_ms(void) {
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    return (uint64_t)now.tv_sec * 1000u + (uint64_t)now.tv_nsec / 1000000u;
#endif
}

static int modbus_socket_read_exact(int fd, uint8_t *buffer, size_t length,
                                    uint64_t deadline_ms) {
    size_t done = 0;
    while (done < length) {
        uint64_t now = modbus_monotonic_ms();
        if (now == 0 || now >= deadline_ms) return 0;
        uint64_t remaining = deadline_ms - now;
        fd_set read_set;
        FD_ZERO(&read_set);
#ifdef _WIN32
        SOCKET socket_fd = (SOCKET)(uintptr_t)fd;
        FD_SET(socket_fd, &read_set);
#else
        FD_SET(fd, &read_set);
#endif
        struct timeval timeout = {
            .tv_sec = (long)(remaining / 1000u),
            .tv_usec = (long)((remaining % 1000u) * 1000u)
        };
#ifdef _WIN32
        int ready = select(0, &read_set, NULL, NULL, &timeout);
#else
        int ready = select(fd + 1, &read_set, NULL, NULL, &timeout);
#endif
        if (ready <= 0) return 0;
#ifdef _WIN32
        int received = recv(socket_fd, (char *)buffer + done,
                            (int)(length - done), 0);
#else
        ssize_t received = recv(fd, buffer + done, length - done, 0);
#endif
        if (received <= 0) return 0;
        done += (size_t)received;
    }
    return 1;
}

static int modbus_rtu_read_exact(int fd, uint8_t *buffer, size_t length,
                                uint64_t deadline_ms) {
    size_t done = 0;
#ifdef _WIN32
    intptr_t raw_handle = _get_osfhandle(fd);
    if (raw_handle == -1) return 0;
    HANDLE serial_handle = (HANDLE)raw_handle;
    while (done < length) {
        uint64_t now = modbus_monotonic_ms();
        if (now == 0 || now >= deadline_ms) return 0;
        uint64_t remaining = deadline_ms - now;
        COMMTIMEOUTS previous_timeouts;
        if (!GetCommTimeouts(serial_handle, &previous_timeouts)) return 0;
        COMMTIMEOUTS bounded_timeouts = previous_timeouts;
        bounded_timeouts.ReadIntervalTimeout = MAXDWORD;
        bounded_timeouts.ReadTotalTimeoutMultiplier = 0;
        bounded_timeouts.ReadTotalTimeoutConstant =
            (DWORD)(remaining > MAXDWORD - 1u ? MAXDWORD - 1u : remaining);
        if (!SetCommTimeouts(serial_handle, &bounded_timeouts)) return 0;
        DWORD received = 0;
        BOOL read_ok = ReadFile(serial_handle, buffer + done,
                                (DWORD)(length - done), &received, NULL);
        (void)SetCommTimeouts(serial_handle, &previous_timeouts);
        if (!read_ok || received == 0) return 0;
        done += (size_t)received;
    }
#else
    while (done < length) {
        uint64_t now = modbus_monotonic_ms();
        if (now == 0 || now >= deadline_ms) return 0;
        uint64_t remaining = deadline_ms - now;
        fd_set read_set;
        FD_ZERO(&read_set);
        FD_SET(fd, &read_set);
        struct timeval timeout = {
            .tv_sec = (long)(remaining / 1000u),
            .tv_usec = (long)((remaining % 1000u) * 1000u)
        };
        int ready = select(fd + 1, &read_set, NULL, NULL, &timeout);
        if (ready <= 0) return 0;
        ssize_t received = read(fd, buffer + done, length - done);
        if (received <= 0) return 0;
        done += (size_t)received;
    }
#endif
    return 1;
}

static uint16_t modbus_rtu_crc16(const uint8_t *data, size_t length) {
    uint16_t crc = 0xFFFF;
    for (size_t i = 0; i < length; ++i) {
        crc ^= data[i];
        for (int bit = 0; bit < 8; ++bit)
            crc = (crc & 1u) ? (uint16_t)((crc >> 1) ^ 0xA001u)
                             : (uint16_t)(crc >> 1);
    }
    return crc;
}

/* Receive one complete MEI response without libmodbus's fixed-length
 * confirmation parser (which treats byte 2B/0E as a byte-count response). */
static int receive_mei_response(worker_t *w, uint8_t *response,
                                size_t capacity, int *response_length) {
    int fd = modbus_get_socket(w->modbus);
    if (fd < 0) return 0;
    uint64_t now = modbus_monotonic_ms();
    if (now == 0) return 0;
    uint64_t deadline_ms = now + (uint64_t)w->timeout_ms;

    if (strcmp(w->protocol, "modbus-tcp") == 0) {
        uint8_t mbap[7];
        if (!modbus_socket_read_exact(fd, mbap, sizeof(mbap), deadline_ms))
            return 0;
        uint16_t length = (uint16_t)(((uint16_t)mbap[4] << 8) | mbap[5]);
        /* libmodbus raw requests use TID zero; validate it rather than
           accepting a stale response from a previous transaction. */
        if (mbap[0] != 0 || mbap[1] != 0 || mbap[2] != 0 || mbap[3] != 0
            || length < 2 || length > capacity)
            return 0;
        response[0] = mbap[6];
        if (!modbus_socket_read_exact(fd, response + 1, length - 1,
                                      deadline_ms))
            return 0;
        *response_length = (int)length;
        return 1;
    }

    /* Read the RTU function first to distinguish exception and MEI frames. */
    if (capacity < 10 || !modbus_rtu_read_exact(fd, response, 2, deadline_ms))
        return 0;
    if (response[1] == 0xAB) {
        if (!modbus_rtu_read_exact(fd, response + 2, 3, deadline_ms))
            return 0;
        uint16_t expected_crc = modbus_rtu_crc16(response, 3);
        uint16_t actual_crc = (uint16_t)(response[3]
                                | ((uint16_t)response[4] << 8));
        if (expected_crc != actual_crc) return 0;
        *response_length = 5;
        return 1;
    }
    if (response[1] != 0x2B
        || !modbus_rtu_read_exact(fd, response + 2, 6, deadline_ms))
        return 0;

    size_t used = 8;
    uint8_t count = response[7];
    for (uint8_t i = 0; i < count; ++i) {
        if (used + 4u > capacity
            || !modbus_rtu_read_exact(fd, response + used, 2, deadline_ms))
            return 0;
        uint8_t value_length = response[used + 1];
        used += 2;
        if (used + value_length + 2u > capacity
            || !modbus_rtu_read_exact(fd, response + used, value_length,
                                         deadline_ms))
            return 0;
        used += value_length;
    }
    if (!modbus_rtu_read_exact(fd, response + used, 2, deadline_ms))
        return 0;
    uint16_t expected_crc = modbus_rtu_crc16(response, used);
    uint16_t actual_crc = (uint16_t)(response[used]
                            | ((uint16_t)response[used + 1] << 8));
    if (expected_crc != actual_crc) return 0;
    used += 2;
    *response_length = (int)used;
    return 1;
}

/* Read-only Modbus Encapsulated Interface Transport: Read Device Identification. */
static json_t *handle_device_identification(worker_t *w, json_t *payload,
                                            const char **kind) {
    json_int_t endpoint, unit, timeout, read_code;
    const char *protocol = get_string(payload, "protocol");
    if (!protocol || strcmp(protocol, w->protocol) != 0
        || (strcmp(w->protocol, "modbus-tcp") != 0
            && strcmp(w->protocol, "modbus-rtu") != 0))
        return error_payload("PROTOCOL_SCOPE_MISMATCH", "Modbus transport mismatch");
    if (strcmp(w->protocol, "modbus-tcp") == 0) {
        const char *host = get_string(payload, "host");
        if (!host || strcmp(host, w->host) != 0
            || !get_int(payload, "port", &endpoint) || endpoint != w->port)
            return error_payload("INVALID_DEVICE_IDENTIFICATION", "TCP endpoint mismatch");
    } else {
        const char *port_name = get_string(payload, "serial_port");
        const char *parity = get_string(payload, "parity");
        const char *rts = get_string(payload, "rts_mode");
        if (!rts) rts = "none";
        if (!port_name || strcmp(port_name, w->serial_port) != 0
            || !get_int(payload, "baud_rate", &endpoint) || endpoint != w->baud_rate
            || !parity || parity[0] != w->parity || parity[1] != '\0'
            || !get_int(payload, "data_bits", &endpoint) || endpoint != w->data_bits
            || !get_int(payload, "stop_bits", &endpoint) || endpoint != w->stop_bits
            || strcmp(rts, w->rts_mode) != 0)
            return error_payload("INVALID_DEVICE_IDENTIFICATION", "RTU serial configuration mismatch");
    }
    if (!get_int(payload, "unit_id", &unit) || unit < 0 || unit > 247
        || (strcmp(w->protocol, "modbus-tcp") == 0 && unit != w->unit_id)
        || (strcmp(w->protocol, "modbus-rtu") == 0 && !unit_id_allowed(w, (int)unit))
        || !get_int(payload, "timeout_ms", &timeout) || timeout != w->timeout_ms
        || !get_int(payload, "read_code", &read_code) || read_code < 1 || read_code > 3)
        return error_payload("INVALID_DEVICE_IDENTIFICATION", "Invalid Unit ID, timeout or read code");
    if (!connect_modbus(w)) {
        close_modbus(w); *kind = "read_error";
        return error_payload("CONNECTION_FAILED", "libmodbus connection failed");
    }
    if (modbus_set_slave(w->modbus, (int)unit) == -1) {
        close_modbus(w); *kind = "read_error";
        return error_payload("UNIT_ID_FAILED", "Cannot select Unit ID");
    }

    json_t *objects = json_array();
    uint8_t cursor = 0;
    int pages = 0;
    int complete = 0;
    uint8_t conformity = 0;
    while (!complete && pages < 16) {
        uint8_t request[5] = {(uint8_t)unit, 0x2B, 0x0E, (uint8_t)read_code, cursor};
        uint8_t response[MODBUS_MAX_ADU_LENGTH];
        if (modbus_send_raw_request(w->modbus, request, 5) < 0) {
            int err = errno; close_modbus(w); json_decref(objects);
            char message[128]; snprintf(message, sizeof(message), "MEI send failed (errno=%d)", err);
            *kind = "read_error"; return error_payload("MODBUS_DEVICE_ID_FAILED", message);
        }
        int received = 0;
        if (!receive_mei_response(w, response, sizeof(response), &received)) {
            int err = errno; close_modbus(w); json_decref(objects);
            char message[128]; snprintf(message, sizeof(message), "MEI full-frame receive/CRC failed (errno=%d)", err);
            *kind = "read_error"; return error_payload("MODBUS_DEVICE_ID_FAILED", message);
        }
        int header = 1;
        int end = received - (strcmp(w->protocol, "modbus-rtu") == 0 ? 2 : 0);
        if (header < 1 || end < header + 2
            || (response[header] != 0x2B && response[header] != 0xAB)) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Invalid MEI frame or function");
        }
        if (response[header] == 0xAB) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_UNSUPPORTED", "Device returned a Modbus exception for MEI 0x2B");
        }
        if (response[0] != (uint8_t)unit) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Response Unit ID does not match request");
        }
        if (end < header + 7 || response[header + 1] != 0x0E
            || response[header + 2] != (uint8_t)read_code) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_MALFORMED", "MEI type/read code mismatch");
        }
        conformity = response[header + 3];
        uint8_t more = response[header + 4];
        uint8_t next_id = response[header + 5];
        uint8_t count = response[header + 6];
        if (more != 0 && more != 0xFF) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Invalid more-follows flag");
        }
        size_t pos = (size_t)header + 7u;
        for (uint8_t i = 0; i < count; ++i) {
            if (pos + 2u > (size_t)end) {
                close_modbus(w); json_decref(objects); *kind = "read_error";
                return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Truncated object header");
            }
            uint8_t object_id = response[pos++];
            uint8_t length = response[pos++];
            if (pos + length > (size_t)end || json_array_size(objects) >= 128u) {
                close_modbus(w); json_decref(objects); *kind = "read_error";
                return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Truncated/excessive object data");
            }
            for (size_t j = 0; j < json_array_size(objects); ++j) {
                json_t *prior = json_array_get(objects, j);
                if (json_integer_value(json_object_get(prior, "object_id")) == object_id) {
                    close_modbus(w); json_decref(objects); *kind = "read_error";
                    return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Duplicate object identifier");
                }
            }
            for (uint8_t j = 0; j < length; ++j) {
                if (response[pos + j] < 0x20 || response[pos + j] > 0x7E) {
                    close_modbus(w); json_decref(objects); *kind = "read_error";
                    return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Non-printable object string");
                }
            }
            json_t *item = json_pack("{s:i,s:s#}", "object_id", (int)object_id,
                                     "value", (const char *)&response[pos], (size_t)length);
            if (!item || json_array_append_new(objects, item) != 0) {
                if (item) json_decref(item);
                close_modbus(w); json_decref(objects); *kind = "read_error";
                return error_payload("OUT_OF_MEMORY", "Cannot store MEI object");
            }
            pos += length;
        }
        if (pos != (size_t)end) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_MALFORMED", "Unexpected trailing MEI bytes");
        }
        ++pages;
        if (more == 0) complete = 1;
        else if (count == 0 || next_id <= cursor) {
            close_modbus(w); json_decref(objects); *kind = "read_error";
            return error_payload("MODBUS_DEVICE_ID_MALFORMED", "MEI continuation cursor did not advance");
        } else cursor = next_id;
    }
    if (!complete) {
        close_modbus(w); json_decref(objects); *kind = "read_error";
        return error_payload("MODBUS_DEVICE_ID_LIMIT", "MEI response exceeded 16 pages");
    }
    json_t *result = json_pack("{s:i,s:i,s:i,s:i,s:o,s:s}",
        "unit_id", (int)unit, "read_code", (int)read_code,
        "conformity", (int)conformity, "pages", pages,
        "objects", objects, "transport", w->protocol);
    json_t *out = json_pack("{s:b,s:o}", "transport_ok", 1, "result", result);
    *kind = "device_identification_result";
    return out;
}

static json_t *make_response(worker_t *w, json_t *request, const char *kind, json_t *payload) {
    json_t *response = json_deep_copy(request);
    if (!response) return NULL;
    char id[37];
    if (!make_uuid(id)) { json_decref(response); return NULL; }
    json_object_set_new(response, "message_id", json_string(id));
    json_object_set_new(response, "kind", json_string(kind));
    json_object_set_new(response, "sequence", json_integer((json_int_t)++w->outgoing_sequence));
    json_object_set_new(response, "correlation_id", json_deep_copy(json_object_get(request, "message_id")));
    json_object_set_new(response, "payload", payload);
    return response;
}

static int same_scope(worker_t *w, json_t *request) {
    json_int_t generation;
    return copy_required(w->installation_id, sizeof(w->installation_id), request, "installation_id")
        && copy_required(w->project_id, sizeof(w->project_id), request, "project_id")
        && copy_required(w->station_id, sizeof(w->station_id), request, "station_id")
        && copy_required(w->driver_instance_id, sizeof(w->driver_instance_id), request, "driver_instance_id")
        && copy_required(w->worker_id, sizeof(w->worker_id), request, "worker_id")
        && valid_uuid(w->worker_id) && get_int(request, "generation", &generation)
        && generation > 0 && (w->generation = (uint64_t)generation) > 0;
}
static int check_scope(worker_t *w, json_t *request) {
    json_int_t generation;
    return get_int(request, "generation", &generation) && generation > 0
        && (uint64_t)generation == w->generation
        && get_string(request, "installation_id") && strcmp(get_string(request, "installation_id"), w->installation_id) == 0
        && get_string(request, "project_id") && strcmp(get_string(request, "project_id"), w->project_id) == 0
        && get_string(request, "station_id") && strcmp(get_string(request, "station_id"), w->station_id) == 0
        && get_string(request, "driver_instance_id") && strcmp(get_string(request, "driver_instance_id"), w->driver_instance_id) == 0
        && get_string(request, "worker_id") && strcmp(get_string(request, "worker_id"), w->worker_id) == 0;
}

static int process(worker_t *w, json_t *request, int *exit_after) {
    const char *kind = get_string(request, "kind");
    const char *contract = get_string(request, "contract");
    json_int_t version, sequence;
    json_t *payload = json_object_get(request, "payload");
    if (!kind || !contract || strcmp(contract, "avic.driver.ipc") != 0
        || !get_int(request, "version", &version) || version != 1
        || !get_int(request, "sequence", &sequence) || sequence <= 0
        || !json_is_object(payload) || !valid_uuid(get_string(request, "message_id"))) return 0;
    if (!w->initialized) {
        if (strcmp(kind, "initialize") != 0 || !same_scope(w, request)) return 0;
        w->initialized = 1;
    } else if (!check_scope(w, request)) return 0;
    /* Reject replayed/out-of-order commands before touching the protocol stack. */
    if ((uint64_t)sequence <= w->incoming_sequence) return 0;
    w->incoming_sequence = (uint64_t)sequence;

    const char *response_kind = "error";
    json_t *response_payload = NULL;
    if (strcmp(kind, "initialize") == 0) {
        response_kind = "initialized";
        response_payload = json_pack("{s:s,s:i,s:s}", "protocol", "avic.driver.ipc",
                                     "version", 1, "worker_version", "0.1.0");
    } else if (strcmp(kind, "configure") == 0) {
        if (w->started || contains_secret_key(payload)) {
            response_payload = error_payload("INVALID_CONFIGURATION", "Worker running or secret field present");
        } else {
            const char *protocol = get_string(payload, "protocol");
            int valid = 0;
            w->configured = 0;
            w->timeout_ms = 2000;
            json_t *timeout_value = json_object_get(payload, "timeout");
            if (json_is_number(timeout_value)) {
                double timeout_seconds = json_number_value(timeout_value);
                if (timeout_seconds < 0.1 || timeout_seconds > 10.0) {
                    response_payload = error_payload("INVALID_CONFIGURATION", "timeout must be between 0.1 and 10 seconds");
                    goto configure_done;
                }
                w->timeout_ms = (int)(timeout_seconds * 1000.0);
            }
            if (protocol && strcmp(protocol, "modbus-tcp") == 0
                && copy_required(w->host, sizeof(w->host), payload, "host")
                && get_int(payload, "port", &version) && version > 0 && version <= 65535
                && get_int(payload, "unit_id", &sequence) && sequence >= 0 && sequence <= 247) {
                w->port = (int)version; w->unit_id = (int)sequence;
                w->unit_ids[0] = (int)sequence; w->unit_id_count = 1; valid = 1;
            } else if (protocol && strcmp(protocol, "modbus-rtu") == 0
                && copy_required(w->serial_port, sizeof(w->serial_port), payload, "serial_port")
                && get_int(payload, "baud_rate", &version)
                && (version == 1200 || version == 2400 || version == 4800 || version == 9600
                    || version == 19200 || version == 38400 || version == 57600 || version == 115200)
                && get_int(payload, "unit_id", &sequence) && sequence >= 1 && sequence <= 247) {
                const char *parity = get_string(payload, "parity");
                const char *rts = get_string(payload, "rts_mode");
                json_int_t data_bits, stop_bits;
                if (parity && strlen(parity) == 1
                    && (parity[0] == 'N' || parity[0] == 'E' || parity[0] == 'O')
                    && get_int(payload, "data_bits", &data_bits) && data_bits >= 5 && data_bits <= 8
                    && get_int(payload, "stop_bits", &stop_bits) && (stop_bits == 1 || stop_bits == 2)
                    && (!rts || strcmp(rts, "none") == 0 || strcmp(rts, "up") == 0 || strcmp(rts, "down") == 0)
                    && parse_unit_ids(w, payload, (int)sequence)) {
                    w->baud_rate = (int)version;
                    w->parity = parity[0]; w->data_bits = (int)data_bits; w->stop_bits = (int)stop_bits;
                    snprintf(w->rts_mode, sizeof(w->rts_mode), "%s", rts ? rts : "none");
                    valid = 1;
                }
            }
            if (valid) {
                memcpy(w->protocol, protocol, strlen(protocol) + 1); w->configured = 1;
                response_kind = "configured";
                response_payload = json_pack("{s:b,s:s}", "configured", 1, "protocol", protocol);
            } else if (!response_payload) {
                response_payload = error_payload("INVALID_CONFIGURATION", "Invalid Modbus TCP/RTU configuration");
            }
        }
configure_done:
        ;
    } else if (strcmp(kind, "start") == 0) {
        if (!w->configured) response_payload = error_payload("CONFIGURE_REQUIRED", "Configure worker first");
        else { w->started = 1; response_kind = "status";
               response_payload = json_pack("{s:s,s:b}", "state", "RUNNING", "write_supported", 0); }
    } else if (strcmp(kind, "read") == 0) {
        if (!w->started) response_payload = error_payload("DRIVER_NOT_RUNNING", "Worker is not running");
        else if (contains_secret_key(payload)) response_payload = error_payload("SECRET_IN_REQUEST", "Secret field rejected");
        else response_payload = handle_read(w, payload, &response_kind);
    } else if (strcmp(kind, "read_device_identification") == 0) {
        if (!w->started) response_payload = error_payload("DRIVER_NOT_RUNNING", "Worker is not running");
        else if (contains_secret_key(payload)) response_payload = error_payload("SECRET_IN_REQUEST", "Secret field rejected");
        else response_payload = handle_device_identification(w, payload, &response_kind);
    } else if (strcmp(kind, "stop") == 0) {
        w->started = 0; close_modbus(w); response_kind = "status";
        response_payload = json_pack("{s:s,s:b}", "state", "STOPPED", "write_supported", 0);
    } else if (strcmp(kind, "get_status") == 0) {
        response_kind = "status";
        response_payload = json_pack("{s:s,s:b,s:b}", "state", w->started ? "RUNNING" : "STOPPED",
                                     "configured", w->configured, "write_supported", 0);
    } else if (strcmp(kind, "shutdown") == 0) {
        w->started = 0; close_modbus(w); response_kind = "status"; *exit_after = 1;
        response_payload = json_pack("{s:s,s:b}", "state", "STOPPED", "shutdown", 1);
    } else if (strcmp(kind, "write") == 0 || strcmp(kind, "write_point") == 0) {
        response_payload = error_payload("WRITE_DISABLED", "Field writes are disabled in Worker v1");
    } else {
        response_payload = error_payload("UNKNOWN_COMMAND", "Unsupported IPC command");
    }
    if (!response_payload) return 0;
    json_t *response = make_response(w, request, response_kind, response_payload);
    if (!response) {
#ifdef _WIN32
        fprintf(stderr, "C Worker: response construction failed for command=%s\n", kind);
        fflush(stderr);
#endif
        return 0;
    }
    int ok = write_frame(response);
    if (!ok) {
#ifdef _WIN32
        fprintf(stderr, "C Worker: response frame write failed for command=%s\n", kind);
        fflush(stderr);
#endif
    }
    json_decref(response);
    return ok;
}

int main(int argc, char **argv) {
#ifdef _WIN32
    if (argc == 2 && strcmp(argv[1], "--self-test-com-port-normalizer") == 0)
        return windows_com_port_normalizer_self_test();
#else
    (void)argv;
#endif
    if (argc != 1) {
        fprintf(stderr, "Unsupported command-line arguments\n");
        return 64;
    }
#ifdef _WIN32
    /* IPC frames are binary length-prefixed data, never Windows text streams. */
    int stdin_mode = _setmode(_fileno(stdin), _O_BINARY);
    if (stdin_mode == -1) {
        fprintf(stderr, "C Worker: failed to set stdin binary mode (errno=%d)\n", errno);
        return 4;
    }
    int stdout_mode = _setmode(_fileno(stdout), _O_BINARY);
    if (stdout_mode == -1) {
        fprintf(stderr, "C Worker: failed to set stdout binary mode (errno=%d)\n", errno);
        return 4;
    }
#endif
    worker_t worker;
    memset(&worker, 0, sizeof(worker));
#ifdef _WIN32
    fprintf(stderr, "C Worker: binary IPC streams ready\n");
    fflush(stderr);
#endif
    for (;;) {
        json_t *request = NULL;
        int status = read_frame(&request);
        if (status == 0) break;
        if (status < 0) {
            fprintf(stderr, "C Worker: invalid or truncated IPC frame (errno=%d)\n", errno);
            fflush(stderr);
            close_modbus(&worker); return 2;
        }
        int should_exit = 0;
        const char *command = get_string(request, "kind");
        /* Used by Windows diagnostics; keep strict -Werror builds clean on POSIX. */
        (void)command;
        int ok = process(&worker, request, &should_exit);
        if (!ok) {
            fprintf(stderr, "C Worker: IPC command rejected or response failed (command=%s, initialized=%d, incoming_sequence=%llu)\n",
                    command ? command : "<missing>", worker.initialized,
                    (unsigned long long)worker.incoming_sequence);
            fflush(stderr);
        }
        json_decref(request);
        if (!ok) { close_modbus(&worker); return 3; }
        if (should_exit) break;
    }
    close_modbus(&worker);
    return 0;
}
