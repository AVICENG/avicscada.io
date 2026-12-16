#include "mstp_platform_service.h"

#include <string.h>

static avic_mstp_serial_status default_configure(
    intptr_t handle, const avic_mstp_config *config)
{
    return avic_mstp_serial_configure_inherited(handle, config);
}

static avic_mstp_serial_status default_read(
    intptr_t handle, uint8_t *buffer, size_t capacity, size_t *bytes_read)
{
    return avic_mstp_serial_read(handle, buffer, capacity, bytes_read);
}

static avic_mstp_serial_status default_send(
    intptr_t handle, const uint8_t *frame, size_t length)
{
    return avic_mstp_serial_write_frame(handle, frame, length);
}

static const avic_mstp_platform_io DEFAULT_IO = {
    default_configure,
    default_read,
    default_send
};

static bool io_valid(const avic_mstp_platform_io *io)
{
    return io != NULL && io->configure != NULL &&
           io->read != NULL && io->send_frame != NULL;
}

static bool session_valid(
    const avic_mstp_platform_service *service, uint64_t generation)
{
    return service != NULL &&
           service->state == AVIC_MSTP_PLATFORM_RUNNING &&
           generation != 0u && generation == service->generation &&
           service->inherited_handle != (intptr_t)-1;
}

typedef struct callback_context {
    avic_mstp_platform_service *service;
} callback_context;

static void receive_frame(const avic_mstp_frame *frame, void *opaque)
{
    callback_context *context = (callback_context *)opaque;
    avic_mstp_platform_service *service;
    if (context == NULL || context->service == NULL || frame == NULL) {
        return;
    }
    service = context->service;
    if (service->state == AVIC_MSTP_PLATFORM_RUNNING &&
        service->frame_callback != NULL) {
        service->frame_callback(service->generation, frame,
                                service->callback_context);
    }
}

void avic_mstp_platform_service_init(
    avic_mstp_platform_service *service,
    const avic_mstp_platform_io *io,
    avic_mstp_platform_frame_callback callback,
    void *callback_context_value)
{
    if (service == NULL) {
        return;
    }
    memset(service, 0, sizeof(*service));
    service->state = AVIC_MSTP_PLATFORM_STOPPED;
    service->inherited_handle = (intptr_t)-1;
    service->io = io != NULL ? *io : DEFAULT_IO;
    service->frame_callback = callback;
    service->callback_context = callback_context_value;
    avic_mstp_rx_parser_init(&service->rx);
}

avic_mstp_serial_status avic_mstp_platform_service_start(
    avic_mstp_platform_service *service, intptr_t inherited_handle,
    uint64_t generation, const avic_mstp_config *config)
{
    avic_mstp_serial_status status;
    if (service == NULL || config == NULL || inherited_handle == (intptr_t)-1 ||
        generation == 0u || !io_valid(&service->io) ||
        service->state != AVIC_MSTP_PLATFORM_STOPPED) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    if (avic_mstp_config_validate(config) != AVIC_MSTP_CONFIG_OK) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    status = service->io.configure(inherited_handle, config);
    if (status != AVIC_MSTP_SERIAL_OK) {
        service->state = AVIC_MSTP_PLATFORM_FAULTED;
        service->inherited_handle = (intptr_t)-1;
        service->generation = 0u;
        return status;
    }
    service->config = *config;
    service->inherited_handle = inherited_handle;
    service->generation = generation;
    service->rx_bytes = 0u;
    service->tx_frames = 0u;
    service->io_errors = 0u;
    avic_mstp_rx_parser_init(&service->rx);
    service->state = AVIC_MSTP_PLATFORM_RUNNING;
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_platform_service_reconfigure(
    avic_mstp_platform_service *service, uint64_t generation,
    const avic_mstp_config *config)
{
    avic_mstp_serial_status status;
    if (!session_valid(service, generation) || config == NULL ||
        avic_mstp_config_validate(config) != AVIC_MSTP_CONFIG_OK) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    if (strcmp(service->config.serial_port, config->serial_port) != 0) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    status = service->io.configure(service->inherited_handle, config);
    if (status != AVIC_MSTP_SERIAL_OK) {
        service->state = AVIC_MSTP_PLATFORM_FAULTED;
        service->io_errors++;
        return status;
    }
    service->config = *config;
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_platform_service_send_frame(
    avic_mstp_platform_service *service, uint64_t generation,
    const uint8_t *frame, size_t frame_length)
{
    avic_mstp_frame decoded;
    uint8_t payload[AVIC_MSTP_MAX_DATA_LENGTH];
    avic_mstp_frame_status frame_status;
    avic_mstp_serial_status status;
    if (!session_valid(service, generation) || frame == NULL ||
        frame_length == 0u) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    frame_status = avic_mstp_frame_decode(frame, frame_length, &decoded,
                                          payload, sizeof(payload));
    if (frame_status != AVIC_MSTP_FRAME_OK) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    status = service->io.send_frame(service->inherited_handle, frame, frame_length);
    if (status != AVIC_MSTP_SERIAL_OK) {
        service->state = AVIC_MSTP_PLATFORM_FAULTED;
        service->io_errors++;
        return status;
    }
    service->tx_frames++;
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_platform_service_poll_rx(
    avic_mstp_platform_service *service, uint64_t generation,
    size_t *bytes_consumed)
{
    uint8_t buffer[AVIC_MSTP_PLATFORM_RX_CHUNK];
    size_t bytes_read = 0u;
    avic_mstp_serial_status status;
    callback_context context;
    if (bytes_consumed != NULL) {
        *bytes_consumed = 0u;
    }
    if (!session_valid(service, generation) || bytes_consumed == NULL ||
        service->frame_callback == NULL) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    status = service->io.read(service->inherited_handle, buffer,
                              sizeof(buffer), &bytes_read);
    if (status != AVIC_MSTP_SERIAL_OK || bytes_read > sizeof(buffer)) {
        service->state = AVIC_MSTP_PLATFORM_FAULTED;
        service->io_errors++;
        return status == AVIC_MSTP_SERIAL_OK
            ? AVIC_MSTP_SERIAL_IO_FAILED : status;
    }
    if (bytes_read == 0u) {
        return AVIC_MSTP_SERIAL_OK;
    }
    context.service = service;
    (void)avic_mstp_rx_parser_feed(&service->rx, buffer, bytes_read,
                                  receive_frame, &context);
    service->rx_bytes += bytes_read;
    *bytes_consumed = bytes_read;
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_platform_service_stop(
    avic_mstp_platform_service *service, uint64_t generation)
{
    if (service == NULL || generation == 0u ||
        service->generation != generation ||
        (service->state != AVIC_MSTP_PLATFORM_RUNNING &&
         service->state != AVIC_MSTP_PLATFORM_FAULTED)) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    service->frame_callback = NULL;
    service->callback_context = NULL;
    service->inherited_handle = (intptr_t)-1;
    service->generation = 0u;
    memset(&service->config, 0, sizeof(service->config));
    avic_mstp_rx_parser_init(&service->rx);
    service->state = AVIC_MSTP_PLATFORM_STOPPED;
    return AVIC_MSTP_SERIAL_OK;
}
