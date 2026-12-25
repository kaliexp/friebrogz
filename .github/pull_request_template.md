## What and why

<!-- One or two sentences. Link the issue or task if there is one. -->

## What I ran

<!-- Paste the commands and the result. Example:
cargo test --locked -p friebrogz-core -p friebrogz-blocker -p friebrogz-ext -p friebrogz-ui  -> ok
-->

## What I could not run

<!-- Anything that needs a Servo build, a display, a network or another OS. "Nothing" if you ran it all. -->

## Risks

<!-- Behavior changes, new dependencies, changes to the RPC bridge, extension handling,
persistent file formats or the Servo feature set. "None" if there are none. -->

## Checklist

- [ ] Tests added or updated for the behavior I changed, including malformed input where the code parses external data
- [ ] New user-facing strings exist in English and Russian
- [ ] No `unwrap`/`expect`/`panic!` added to non-test code that handles input from files, network, pages or extensions
- [ ] Servo feature set, `servo` version and `rust-toolchain.toml` unchanged (or the change is the point of this PR)
