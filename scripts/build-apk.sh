#!/usr/bin/env bash
# Gera dist/AnyRust.apk ou, com CONTROLE=1, dist/AnyRust-controle-total.apk.
#
# Precisa de: Rust, cargo-ndk, JDK 17+, e ANDROID_HOME com
# platforms;android-34, build-tools;35.0.0 (ou mais novo) e um NDK.
#
# Assinatura: usa ANYRUST_KEYSTORE e ANYRUST_KEYSTORE_PASS se existirem. Sem
# isso, cria uma chave de testes em ~/.android/debug.keystore.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${ANDROID_HOME:?defina ANDROID_HOME com o SDK do Android}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
TOOLS="$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)"
JAR="$ANDROID_HOME/platforms/android-34/android.jar"
# Celulares antigos, de 32 bits: ABIS="arm64-v8a armeabi-v7a".
ABIS="${ABIS:-arm64-v8a}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
IFS=. read -r MA MI PA <<<"$VERSION"
CODE=$((MA * 10000 + MI * 100 + PA))

# Sem CONTROLE=1, o APK não traz o serviço de Acessibilidade: o celular controla
# outros aparelhos e mostra a tela, mas não pode ser controlado.
CONTROLE="${CONTROLE:-0}"

OUT=target/apk
rm -rf "$OUT"
mkdir -p "$OUT"/{classes,dex,gen,lib} dist

# Tira do binário os caminhos desta máquina.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/anyrust"

targets=()
for a in $ABIS; do targets+=(-t "$a"); done
# API 26: a primeira com tudo o que usamos do MediaCodec e dos gestos.
cargo ndk "${targets[@]}" -P 26 -o "$OUT/lib" build --release --lib -p anyrust-app

# O OpenH264 é C++, e o Android não traz essa biblioteca: ela vai no APK.
LLVM="$(ls -d "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*)"
for a in $ABIS; do
    case "$a" in
        arm64-v8a) triple=aarch64-linux-android ;;
        armeabi-v7a) triple=arm-linux-androideabi ;;
        x86_64) triple=x86_64-linux-android ;;
        x86) triple=i686-linux-android ;;
        *) echo "ABI desconhecida: $a" >&2; exit 1 ;;
    esac
    "$LLVM/bin/llvm-strip" --strip-unneeded -o "$OUT/lib/$a/libc++_shared.so" \
        "$LLVM/sysroot/usr/lib/$triple/libc++_shared.so"
done

cp -r android/res "$OUT/res"
if [ "$CONTROLE" = 1 ]; then
    cp android/AndroidManifest.xml "$OUT/AndroidManifest.xml"
    NAME=AnyRust-controle-total
else
    sed '/<!-- controle -->/,/<!-- \/controle -->/d' android/AndroidManifest.xml >"$OUT/AndroidManifest.xml"
    rm "$OUT/res/xml/control.xml"
    NAME=AnyRust
fi
"$TOOLS/aapt2" compile --dir "$OUT/res" -o "$OUT/res.zip"
"$TOOLS/aapt2" link -o "$OUT/base.apk" -I "$JAR" --manifest "$OUT/AndroidManifest.xml" \
    --min-sdk-version 26 --target-sdk-version 34 \
    --version-code "$CODE" --version-name "$VERSION" --java "$OUT/gen" "$OUT/res.zip"

find android/java "$OUT/gen" -name '*.java' >"$OUT/sources"
if [ "$CONTROLE" != 1 ]; then sed -i '/ControlService.java$/d' "$OUT/sources"; fi
javac -nowarn -source 11 -target 11 -encoding UTF-8 -classpath "$JAR" \
    -d "$OUT/classes" "@$OUT/sources"
find "$OUT/classes" -name '*.class' >"$OUT/classlist"
"$TOOLS/d8" --release --min-api 26 --lib "$JAR" --output "$OUT/dex" "@$OUT/classlist"

(cd "$OUT/dex" && zip -q ../base.apk classes.dex)
# Sem compressão: o Android carrega a biblioteca direto do APK.
# Cópias soltas das dependências, que o app não carrega.
find "$OUT/lib" -name 'libiroh*.so' -delete
(cd "$OUT" && find lib -name '*.so' | zip -q -0 base.apk -@)

KS="${ANYRUST_KEYSTORE:-$HOME/.android/debug.keystore}"
export KS_PASS="${ANYRUST_KEYSTORE_PASS:-android}"
if [ ! -f "$KS" ]; then
    mkdir -p "$(dirname "$KS")"
    keytool -genkeypair -keystore "$KS" -storepass "$KS_PASS" -keypass "$KS_PASS" \
        -alias anyrust -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=AnyRust teste"
fi
"$TOOLS/zipalign" -f -P 16 4 "$OUT/base.apk" "$OUT/aligned.apk"
"$TOOLS/apksigner" sign --ks "$KS" --ks-pass env:KS_PASS --out "dist/$NAME.apk" "$OUT/aligned.apk"
"$TOOLS/apksigner" verify --min-sdk-version 26 "dist/$NAME.apk"
ls -lh "dist/$NAME.apk"
