package io.github.zmalux.anyrust;

/** Avisos do Android para o código em Rust. */
final class Bridge {
    static final int TEXT = 0;
    static final int BACKSPACE = 1;
    static final int ENTER = 2;

    static {
        System.loadLibrary("anyrust_app");
    }

    private Bridge() {}

    static native void typed(int kind, String text);

    /** Espaço coberto pelo sistema e pelo teclado, em pixels. */
    static native void insets(int top, int bottom);

    /** Captura autorizada, ou null quando ela acaba. */
    static native void capture(CaptureService service);

    /** Serviço de toque ligado, ou null quando é desligado. */
    static native void control(ControlService service);
}
