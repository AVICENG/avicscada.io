"""MQTT topic filter utilities shared by native workers and tooling."""

def mqtt_topic_matches(topic_filter: str, topic: str) -> bool:
    """Match an MQTT Topic Filter according to MQTT 3.1.1/5.0 level rules."""
    if not isinstance(topic_filter, str) or not topic_filter:
        return False
    if not isinstance(topic, str) or not topic:
        return False
    if topic.startswith("$") and topic_filter[0] in {"+", "#"}:
        return False
    filters = topic_filter.split("/")
    levels = topic.split("/")
    for index, level_filter in enumerate(filters):
        if level_filter == "#":
            return index == len(filters) - 1
        if index >= len(levels):
            return False
        if level_filter != "+" and level_filter != levels[index]:
            return False
    return len(filters) == len(levels)
