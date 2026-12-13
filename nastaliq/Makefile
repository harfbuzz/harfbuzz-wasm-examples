BASE_FONT=NotoNastaliqUrdu-VF-with-ankr.ttf
TARGET_FONT=NotoNastaliq-Wasm.ttf
WASM=gulzar_shaper_bg.wasm
SOURCE_FILE = NotoNastaliqUrdu.glyphspackage

$(TARGET_FONT): pkg/$(WASM) $(BASE_FONT)
	../bin/otfsurgeon -i $(BASE_FONT) add -o $(TARGET_FONT) Wasm < pkg/$(WASM)

$(BASE_FONT): $(SOURCE_FILE)/* make-wasm-font.py
	fontmake -o variable -g $(SOURCE_FILE) --no-production-names
	python3 make-wasm-font.py variable_ttf/NotoNastaliqUrdu-VF.ttf $(SOURCE_FILE)

pkg/$(WASM): src/*.rs
	wasm-pack build --target web
