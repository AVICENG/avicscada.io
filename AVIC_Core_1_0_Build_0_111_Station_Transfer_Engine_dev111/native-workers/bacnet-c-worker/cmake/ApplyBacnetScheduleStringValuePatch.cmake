if(NOT DEFINED bacnet_stack_SOURCE_DIR OR
   NOT EXISTS "${bacnet_stack_SOURCE_DIR}/src/bacnet/bactimevalue.h" OR
   NOT EXISTS "${bacnet_stack_SOURCE_DIR}/src/bacnet/bactimevalue.c")
  message(FATAL_ERROR "Pinned BACnet Stack source is unavailable for AVIC Schedule String patch")
endif()

set(_avic_timevalue_h "${bacnet_stack_SOURCE_DIR}/src/bacnet/bactimevalue.h")
file(READ "${_avic_timevalue_h}" _avic_timevalue_h_content)
if(NOT _avic_timevalue_h_content MATCHES "AVIC_SCHEDULE_CHARACTER_STRING")
  set(_avic_h_before "${_avic_timevalue_h_content}")
  string(REPLACE
    "#include \"bacnet/datetime.h\""
    "#include \"bacnet/datetime.h\"\n#include \"bacnet/bacstr.h\""
    _avic_timevalue_h_content "${_avic_timevalue_h_content}")
  string(REPLACE
    "uint32_t Enumerated;\n"
    "uint32_t Enumerated;\n        /* AVIC_SCHEDULE_CHARACTER_STRING */\n        BACNET_CHARACTER_STRING Character_String;\n"
    _avic_timevalue_h_content "${_avic_timevalue_h_content}")
  if(_avic_timevalue_h_content STREQUAL _avic_h_before)
    message(FATAL_ERROR "Unable to patch BACnet primitive Schedule value declaration")
  endif()
  file(WRITE "${_avic_timevalue_h}" "${_avic_timevalue_h_content}")
endif()

set(_avic_timevalue_c "${bacnet_stack_SOURCE_DIR}/src/bacnet/bactimevalue.c")
file(READ "${_avic_timevalue_c}" _avic_timevalue_c_content)
if(NOT _avic_timevalue_c_content MATCHES "AVIC_SCHEDULE_CHARACTER_STRING")
  set(_avic_c_before "${_avic_timevalue_c_content}")
  string(REPLACE
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n            return true;"
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n        case BACNET_APPLICATION_TAG_CHARACTER_STRING: /* AVIC_SCHEDULE_CHARACTER_STRING */\n            return true;"
    _avic_timevalue_c_content "${_avic_timevalue_c_content}")
  string(REPLACE
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n                apdu_len =\n                    encode_application_enumerated(apdu, value->type.Enumerated);\n                break;"
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n                apdu_len =\n                    encode_application_enumerated(apdu, value->type.Enumerated);\n                break;\n            case BACNET_APPLICATION_TAG_CHARACTER_STRING: /* AVIC_SCHEDULE_CHARACTER_STRING */\n                apdu_len = encode_application_character_string(\n                    apdu, &value->type.Character_String);\n                break;"
    _avic_timevalue_c_content "${_avic_timevalue_c_content}")
  string(REPLACE
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n            len = bacnet_enumerated_decode(\n                apdu, apdu_size, len_value_type, &local_value.type.Enumerated);\n            break;"
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n            len = bacnet_enumerated_decode(\n                apdu, apdu_size, len_value_type, &local_value.type.Enumerated);\n            break;\n        case BACNET_APPLICATION_TAG_CHARACTER_STRING: /* AVIC_SCHEDULE_CHARACTER_STRING */\n            len = bacnet_character_string_decode(\n                apdu, apdu_size, len_value_type, &local_value.type.Character_String);\n            break;"
    _avic_timevalue_c_content "${_avic_timevalue_c_content}")
  string(REPLACE
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n                if (test_value->type.Enumerated == value->type.Enumerated) {\n                    status = true;\n                }\n                break;"
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n                if (test_value->type.Enumerated == value->type.Enumerated) {\n                    status = true;\n                }\n                break;\n            case BACNET_APPLICATION_TAG_CHARACTER_STRING: /* AVIC_SCHEDULE_CHARACTER_STRING */\n                status = characterstring_same(\n                    &test_value->type.Character_String, &value->type.Character_String);\n                break;"
    _avic_timevalue_c_content "${_avic_timevalue_c_content}")
  string(REPLACE
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n            dest->type.Enumerated = src->type.Enumerated;\n            break;"
    "case BACNET_APPLICATION_TAG_ENUMERATED:\n            dest->type.Enumerated = src->type.Enumerated;\n            break;\n        case BACNET_APPLICATION_TAG_CHARACTER_STRING: /* AVIC_SCHEDULE_CHARACTER_STRING */\n            if (!characterstring_copy(\n                    &dest->type.Character_String, &src->type.Character_String)) {\n                return false;\n            }\n            break;"
    _avic_timevalue_c_content "${_avic_timevalue_c_content}")
  if(_avic_timevalue_c_content STREQUAL _avic_c_before)
    message(FATAL_ERROR "Unable to patch BACnet Schedule primitive CharacterString codec")
  endif()
  file(WRITE "${_avic_timevalue_c}" "${_avic_timevalue_c_content}")
endif()
