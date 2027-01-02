.PHONY: ci check

ci: check
	python3 scripts/check-public-source.py

check:
	./dev fmt --check
	./dev clippy --release --locked --all-targets -- -D warnings
	./dev test --release --locked
	./dev build --release --locked
	./target/release/quadsworth --help >/dev/null
	node --test tests/design.mjs
