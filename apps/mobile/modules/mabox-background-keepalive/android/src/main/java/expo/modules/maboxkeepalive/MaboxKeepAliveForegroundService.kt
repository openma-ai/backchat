package expo.modules.maboxkeepalive

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

internal object MaboxKeepAliveRegistry {
  @Volatile var activeTaskId: String? = null
  @Volatile var activeTitle: String = "Mabox local runtime"
  @Volatile var activeSubtitle: String = "Running on-device sandbox job"
  @Volatile var expiringListener: ((Map<String, Any>) -> Unit)? = null

  fun emitExpiring(taskId: String, reason: String) {
    expiringListener?.invoke(
      mapOf(
        "taskId" to taskId,
        "reason" to reason,
        "platform" to "android",
      )
    )
  }
}

class MaboxKeepAliveForegroundService : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    when (intent?.action) {
      ACTION_STOP -> {
        stopSelfAndRelease()
        return START_NOT_STICKY
      }
      ACTION_UPDATE -> {
        val taskId = intent.getStringExtra(EXTRA_TASK_ID) ?: MaboxKeepAliveRegistry.activeTaskId
        val title = intent.getStringExtra(EXTRA_TITLE) ?: MaboxKeepAliveRegistry.activeTitle
        val subtitle =
          intent.getStringExtra(EXTRA_SUBTITLE) ?: MaboxKeepAliveRegistry.activeSubtitle
        val completed = intent.getIntExtra(EXTRA_COMPLETED, 0)
        val total = intent.getIntExtra(EXTRA_TOTAL, 0)
        if (taskId != null && taskId == MaboxKeepAliveRegistry.activeTaskId) {
          MaboxKeepAliveRegistry.activeTitle = title
          MaboxKeepAliveRegistry.activeSubtitle = subtitle
          val manager = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
          manager?.notify(NOTIFICATION_ID, buildNotification(title, subtitle, completed, total))
        }
        return START_NOT_STICKY
      }
      else -> {
        val taskId = intent?.getStringExtra(EXTRA_TASK_ID)
        if (taskId.isNullOrBlank()) {
          stopSelf()
          return START_NOT_STICKY
        }
        val title = intent.getStringExtra(EXTRA_TITLE) ?: "Mabox local runtime"
        val subtitle = intent.getStringExtra(EXTRA_SUBTITLE) ?: "Running on-device sandbox job"
        MaboxKeepAliveRegistry.activeTaskId = taskId
        MaboxKeepAliveRegistry.activeTitle = title
        MaboxKeepAliveRegistry.activeSubtitle = subtitle
        ensureChannel()
        val notification = buildNotification(title, subtitle, 0, 0)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
          ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            notification,
            ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
          )
        } else {
          startForeground(NOTIFICATION_ID, notification)
        }
        return START_NOT_STICKY
      }
    }
  }

  override fun onTimeout(startId: Int, fgsType: Int) {
    val taskId = MaboxKeepAliveRegistry.activeTaskId ?: "unknown"
    MaboxKeepAliveRegistry.emitExpiring(taskId, "android_fgs_timeout")
    stopSelfAndRelease()
  }

  override fun onDestroy() {
    MaboxKeepAliveRegistry.activeTaskId = null
    super.onDestroy()
  }

  private fun stopSelfAndRelease() {
    MaboxKeepAliveRegistry.activeTaskId = null
    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    stopSelf()
  }

  private fun ensureChannel() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
    val manager = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
    if (manager.getNotificationChannel(CHANNEL_ID) != null) return
    val channel =
      NotificationChannel(
        CHANNEL_ID,
        "Mabox Local Sandbox",
        NotificationManager.IMPORTANCE_LOW,
      ).apply {
        description = "Keeps on-device Mabox Wasm tasks running while backgrounded."
        setShowBadge(false)
      }
    manager.createNotificationChannel(channel)
  }

  private fun buildNotification(
    title: String,
    subtitle: String,
    completed: Int,
    total: Int,
  ): Notification {
    val smallIcon = applicationInfo.icon.takeIf { it != 0 } ?: android.R.drawable.stat_notify_sync
    val builder =
      NotificationCompat.Builder(this, CHANNEL_ID)
        .setSmallIcon(smallIcon)
        .setContentTitle(title)
        .setContentText(subtitle)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setSilent(true)
        .setPriority(NotificationCompat.PRIORITY_LOW)
    if (total > 0) {
      builder.setProgress(total, completed.coerceIn(0, total), false)
    }
    return builder.build()
  }

  companion object {
    const val CHANNEL_ID = "mabox_local_runtime_keepalive"
    const val NOTIFICATION_ID = 42_601
    const val ACTION_START = "expo.modules.maboxkeepalive.START"
    const val ACTION_UPDATE = "expo.modules.maboxkeepalive.UPDATE"
    const val ACTION_STOP = "expo.modules.maboxkeepalive.STOP"
    const val EXTRA_TASK_ID = "task_id"
    const val EXTRA_TITLE = "title"
    const val EXTRA_SUBTITLE = "subtitle"
    const val EXTRA_COMPLETED = "completed"
    const val EXTRA_TOTAL = "total"
  }
}
