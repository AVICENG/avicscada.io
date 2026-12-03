#include "mqtt_config.h"

#include <string.h>

static int valid_topic_text(const char *value, size_t max_bytes)
{
    if (!value) return 0;
    size_t length = strlen(value);
    if (length == 0 || length > max_bytes) return 0;
    for (size_t i = 0; i < length; ++i) {
        unsigned char ch = (unsigned char)value[i];
        if (ch == 0 || ch < 0x20u || ch == 0x7fu) return 0;
    }
    return 1;
}

int avic_mqtt_topic_filter_valid(const char *filter)
{
    if (!valid_topic_text(filter, AVIC_MQTT_MAX_TOPIC_BYTES)) return 0;
    const char *segment = filter;
    size_t segment_length = 0;
    for (const char *p = filter;; ++p) {
        char ch = *p;
        if (ch == '/' || ch == '\0') {
            if (segment_length > 0) {
                if (memchr(segment, '#', segment_length)
                    && !(segment_length == 1 && segment[0] == '#'
                         && (ch == '\0' || (ch == '/' && p[1] == '\0')))) return 0;
                if (memchr(segment, '+', segment_length)
                    && !(segment_length == 1 && segment[0] == '+')) return 0;
            }
            if (ch == '\0') break;
            segment = p + 1;
            segment_length = 0;
        } else {
            ++segment_length;
        }
    }
    /* MQTT '#' must occupy the final complete level, including /# form. */
    const char *hash = strchr(filter, '#');
    if (hash && hash[1] != '\0') return 0;
    return 1;
}

int avic_mqtt_topic_matches(const char *filter, const char *topic)
{
    if (!avic_mqtt_topic_filter_valid(filter)
        || !valid_topic_text(topic, AVIC_MQTT_MAX_TOPIC_BYTES)
        || strchr(topic, '+') || strchr(topic, '#')) return 0;
    if (topic[0] == '$' && filter[0] != '$') return 0;

    const char *f = filter;
    const char *t = topic;
    for (;;) {
        const char *f_end = strchr(f, '/');
        const char *t_end = strchr(t, '/');
        size_t f_len = f_end ? (size_t)(f_end - f) : strlen(f);
        size_t t_len = t_end ? (size_t)(t_end - t) : strlen(t);

        if (f_len == 1 && f[0] == '#') return 1;
        if (!(f_len == 1 && f[0] == '+')) {
            if (f_len != t_len || memcmp(f, t, f_len) != 0) return 0;
        }

        if (!f_end || !t_end) {
            if (f_end && !t_end) {
                const char *remaining = f_end + 1;
                return strcmp(remaining, "#") == 0;
            }
            return !f_end && !t_end;
        }
        f = f_end + 1;
        t = t_end + 1;
    }
}

static int valid_json_text(const json_t *value, size_t max_bytes)
{
    if (!json_is_string(value)) return 0;
    const char *text = json_string_value(value);
    size_t length = json_string_length(value);
    return text && length == strlen(text) && valid_topic_text(text, max_bytes);
}

static int exact_keys(const json_t *object, const char *const *keys, size_t count)
{
    if (!json_is_object(object)) return 0;
    const char *key;
    json_t *value;
    json_object_foreach((json_t *)object, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < count; ++i) {
            if (strcmp(key, keys[i]) == 0) { found = 1; break; }
        }
        if (!found) return 0;
    }
    return 1;
}

int avic_mqtt_validate_bindings(const json_t *bindings)
{
    static const char *const allowed[] = {"point_id", "topic", "qos", "decoder"};
    if (!json_is_array(bindings) || json_array_size(bindings) == 0
        || json_array_size(bindings) > AVIC_MQTT_MAX_BINDINGS) return 0;

    for (size_t i = 0; i < json_array_size(bindings); ++i) {
        json_t *binding = json_array_get((json_t *)bindings, i);
        json_t *point_value = json_object_get(binding, "point_id");
        json_t *topic_value = json_object_get(binding, "topic");
        json_t *qos_value = json_object_get(binding, "qos");
        json_t *decoder_value = json_object_get(binding, "decoder");
        const char *decoder = json_is_string(decoder_value) ? json_string_value(decoder_value) : NULL;
        const char *point = json_is_string(point_value) ? json_string_value(point_value) : NULL;
        const char *topic = json_is_string(topic_value) ? json_string_value(topic_value) : NULL;
        if (!exact_keys(binding, allowed, sizeof(allowed) / sizeof(allowed[0]))
            || !valid_json_text(point_value, AVIC_MQTT_MAX_POINT_ID_BYTES)
            || !valid_json_text(topic_value, AVIC_MQTT_MAX_TOPIC_BYTES)
            || !avic_mqtt_topic_filter_valid(topic)
            || !valid_json_text(decoder_value, 31u)
            || !json_is_integer(qos_value)
            || json_integer_value(qos_value) < 0 || json_integer_value(qos_value) > 2
            || !decoder || (strcmp(decoder, "json-number") != 0
                && strcmp(decoder, "json-boolean") != 0
                && strcmp(decoder, "json-string") != 0))
            return 0;

        for (size_t j = 0; j < i; ++j) {
            json_t *previous = json_array_get((json_t *)bindings, j);
            const char *previous_point = json_string_value(json_object_get(previous, "point_id"));
            const char *previous_topic = json_string_value(json_object_get(previous, "topic"));
            if ((previous_point && strcmp(point, previous_point) == 0)
                || (previous_topic && strcmp(topic, previous_topic) == 0)) return 0;
        }
    }
    return 1;
}
