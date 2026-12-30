package io.github.zmalux.anyrust;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.view.Surface;

/** Captura da tela. O Android exige um serviço com notificação visível. */
public final class CaptureService extends Service {
    static final String RESULT = "result";
    static final String DATA = "data";
    private static final String STOP = "stop";
    private static final String CHANNEL = "captura";

    private MediaProjection projection;
    private VirtualDisplay display;

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        if (intent == null || STOP.equals(intent.getAction())) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(1, notification(),
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
        } else {
            startForeground(1, notification());
        }
        release();
        MediaProjectionManager m =
                (MediaProjectionManager) getSystemService(MEDIA_PROJECTION_SERVICE);
        Intent data = intent.getParcelableExtra(DATA);
        projection = m.getMediaProjection(intent.getIntExtra(RESULT, 0), data);
        if (projection == null) {
            stopSelf();
            return START_NOT_STICKY;
        }
        projection.registerCallback(new MediaProjection.Callback() {
            @Override
            public void onStop() {
                stopSelf();
            }
        }, new Handler(Looper.getMainLooper()));
        Bridge.capture(this);
        return START_NOT_STICKY;
    }

    private Notification notification() {
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        nm.createNotificationChannel(new NotificationChannel(
                CHANNEL, "Tela compartilhada", NotificationManager.IMPORTANCE_LOW));
        PendingIntent open = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stop = PendingIntent.getService(this, 1,
                new Intent(this, CaptureService.class).setAction(STOP),
                PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_menu_share)
                .setContentTitle("O AnyRust pode mostrar esta tela")
                .setContentText("Só entra quem você aceitar ou quem tiver a sua senha.")
                .setContentIntent(open)
                .setOngoing(true)
                .addAction(new Notification.Action.Builder(null, "Parar", stop).build())
                .build();
    }

    /** Largura, altura e densidade da tela na posição atual. */
    int[] size() {
        DisplayMetrics m = new DisplayMetrics();
        DisplayManager d = (DisplayManager) getSystemService(DISPLAY_SERVICE);
        d.getDisplay(0).getRealMetrics(m);
        return new int[] {m.widthPixels, m.heightPixels, m.densityDpi};
    }

    /** Desenha a tela em `surface`. O Android 14 só deixa criar uma vez. */
    synchronized void attach(Surface surface, int w, int h, int dpi) {
        if (projection == null) {
            throw new IllegalStateException("a captura foi encerrada");
        }
        if (display == null) {
            display = projection.createVirtualDisplay("AnyRust", w, h, dpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, null);
        } else {
            display.resize(w, h, dpi);
            display.setSurface(surface);
        }
    }

    synchronized void detach() {
        if (display != null) {
            display.setSurface(null);
        }
    }

    void stopCapture() {
        stopSelf();
    }

    private synchronized void release() {
        if (display != null) {
            display.release();
            display = null;
        }
        if (projection != null) {
            projection.stop();
            projection = null;
        }
    }

    @Override
    public void onDestroy() {
        Bridge.capture(null);
        release();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
