build-app:
	cargo build --release --bin neothesia
run-app:
	cargo run --release --bin neothesia

install-app:
	cargo install --path neothesia

build-icons:
	rm -rf target/neothesia-icons
	SOURCE_DATE_EPOCH=0 uvx --from nanoemoji==0.16.0 nanoemoji \
		--color_format glyf \
		--family "Neothesia Icons" \
		--output_file neothesia-icons.ttf \
		--upem 1000 \
		--ascender 850 \
		--descender=-150 \
		--width 1000 \
		--version_major 1 \
		--version_minor 1 \
		--build_dir target/neothesia-icons \
		assets/fonts/neothesia-icons-src/*.svg
	cp target/neothesia-icons/neothesia-icons.ttf assets/fonts/neothesia-icons.ttf

check-recorder:
	cargo check -p neothesia-cli
build-recorder:
	cargo build --release -p neothesia-cli
run-recorder:
	cargo run --release -p neothesia-cli -- $(file)

# Phone and browser client, needs: rustup target add wasm32-unknown-unknown
# and wasm-bindgen-cli in the version that Cargo.lock uses for wasm-bindgen
build-web:
	cargo build -p neothesia-web --target wasm32-unknown-unknown --profile release-web
	wasm-bindgen --target web --no-typescript --out-dir target/web \
		target/wasm32-unknown-unknown/release-web/neothesia_web.wasm
	cp neothesia-web/www/* target/web/

# Android app, needs a JDK and the Android SDK
build-android:
	neothesia-android/build.sh
	mkdir -p target/web
	cp target/android/neothesia-remote.apk target/web/

# Installs for the current user and starts at login
install-remote: build-web
	cargo build --release -p neothesia-remote
	install -Dm755 target/release/neothesia-remote ~/.local/bin/neothesia-remote
	mkdir -p ~/.local/share/neothesia/web
	cp target/web/* ~/.local/share/neothesia/web/
	install -Dm644 neothesia-remote/neothesia-remote.service ~/.config/systemd/user/neothesia-remote.service
	systemctl --user daemon-reload
	systemctl --user enable neothesia-remote
	systemctl --user restart neothesia-remote
