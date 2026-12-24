# The comparison lab, docs/LAB.md. `mod lab 'dev/lab/lab.just'` in the root justfile makes these `just lab run`.

[private]
default:
    @just --list lab

# Build QEMU, the guest tool and the VM image from nothing
image *args:
    {{ source_directory() }}/lab image {{ args }}

# Drive both sessions and write artifacts/lab/<time>/, e.g. `run overview --times 2`
run *args:
    {{ source_directory() }}/lab run {{ args }}

# Make the report again from a finished run
report dir:
    {{ source_directory() }}/report {{ dir }}

# End every VM a run left behind
stop:
    {{ source_directory() }}/lab stop

# Unit tests of all of it, clippy and formatting of the guest tool
test:
    {{ source_directory() }}/guest/build test
    {{ source_directory() }}/tests/test_lab.py

# The session handling of `run --real`, tried in a VM
test-session *host:
    {{ source_directory() }}/tests/on-a-vt {{ host }}
