# Load this module in a Linux user's spec. Dotted keys are TOML paths.
def _scalar(value):
    if type(value) not in ["string", "int", "float", "bool"]:
        fail("Dwerg expects a TOML scalar, got " + type(value))
    return json.encode(value)

def _field(value):
    if type(value) == "list":
        return "[" + ", ".join([_scalar(v) for v in value]) + "]"
    return _scalar(value)

def _item(value):
    if type(value) == "dict":
        return "{ " + ", ".join([json.encode(k) + " = " + _field(v) for k, v in value.items()]) + " }"
    return _scalar(value)

def dwerg(settings = {}, extra_config = ""):
    """Declare session defaults without owning the user's settings.toml."""
    lines = []
    for key, value in settings.items():
        encoded = "[" + ", ".join([_item(v) for v in value]) + "]" if type(value) == "list" else _item(value)
        lines.append(key + " = " + encoded)
    return file("~/.config/dwerg/fspec.toml", content = "\n".join(lines + [extra_config, ""]))
