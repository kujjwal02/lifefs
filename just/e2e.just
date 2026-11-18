# End-to-end drivers on patchrome. They need the test accounts in tools/e2e/README.md.

# Run `meet`, `huddle`, `huddle-spike`, `audio` or `assert <file>`. Extra words go to the driver.
e2e command *args:
    bun tools/e2e/src/main.ts {{ command }} {{ args }}
