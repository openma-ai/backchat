package expo.modules.maboxkeepalive

import android.content.Intent
import androidx.core.content.ContextCompat
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

class MaboxBackgroundKeepAliveModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("MaboxBackgroundKeepAlive")

    Events("onExpiring")

    OnStartObserving {
      MaboxKeepAliveRegistry.expiringListener = { payload ->
        sendEvent("onExpiring", payload)
      }
    }

    OnStopObserving {
      MaboxKeepAliveRegistry.expiringListener = null
    }

    OnDestroy {
      MaboxKeepAliveRegistry.expiringListener = null
      releaseInternal()
    }

    AsyncFunction("acquire") { taskId: String, title: String, subtitle: String ->
      val context = appContext.reactContext
        ?: return@AsyncFunction mapOf(
          "acquired" to false,
          "taskId" to taskId,
          "mode" to "none",
          "platform" to "android",
          "reason" to "react_context_unavailable",
        )
      val intent =
        Intent(context, MaboxKeepAliveForegroundService::class.java).apply {
          action = MaboxKeepAliveForegroundService.ACTION_START
          putExtra(MaboxKeepAliveForegroundService.EXTRA_TASK_ID, taskId)
          putExtra(
            MaboxKeepAliveForegroundService.EXTRA_TITLE,
            title.ifBlank { "Mabox local runtime" },
          )
          putExtra(
            MaboxKeepAliveForegroundService.EXTRA_SUBTITLE,
            subtitle.ifBlank { "Running on-device sandbox job" },
          )
        }
      try {
        ContextCompat.startForegroundService(context, intent)
        MaboxKeepAliveRegistry.activeTaskId = taskId
        mapOf(
          "acquired" to true,
          "taskId" to taskId,
          "mode" to "android_foreground_service",
          "platform" to "android",
        )
      } catch (error: RuntimeException) {
        mapOf(
          "acquired" to false,
          "taskId" to taskId,
          "mode" to "none",
          "platform" to "android",
          "reason" to (error.message ?: "android_fgs_start_rejected"),
        )
      }
    }

    Function("updateProgress") { taskId: String, completed: Int, total: Int, subtitle: String? ->
      val context = appContext.reactContext ?: return@Function false
      if (MaboxKeepAliveRegistry.activeTaskId != taskId) return@Function false
      val intent =
        Intent(context, MaboxKeepAliveForegroundService::class.java).apply {
          action = MaboxKeepAliveForegroundService.ACTION_UPDATE
          putExtra(MaboxKeepAliveForegroundService.EXTRA_TASK_ID, taskId)
          putExtra(MaboxKeepAliveForegroundService.EXTRA_COMPLETED, completed)
          putExtra(MaboxKeepAliveForegroundService.EXTRA_TOTAL, total)
          if (!subtitle.isNullOrBlank()) {
            putExtra(MaboxKeepAliveForegroundService.EXTRA_SUBTITLE, subtitle)
          }
        }
      context.startService(intent)
      true
    }

    AsyncFunction("release") { taskId: String ->
      if (MaboxKeepAliveRegistry.activeTaskId != taskId) {
        return@AsyncFunction false
      }
      releaseInternal()
      true
    }

    AsyncFunction("releaseAll") {
      releaseInternal()
    }

    Function("getStatus") {
      val currentId = MaboxKeepAliveRegistry.activeTaskId
      mapOf(
        "active" to (currentId != null),
        "taskId" to currentId,
        "mode" to if (currentId != null) "android_foreground_service" else "none",
        "supportedMode" to "android_foreground_service",
        "platform" to "android",
      )
    }
  }

  private fun releaseInternal() {
    val context = appContext.reactContext
    MaboxKeepAliveRegistry.activeTaskId = null
    if (context == null) return
    val stopIntent =
      Intent(context, MaboxKeepAliveForegroundService::class.java).apply {
        action = MaboxKeepAliveForegroundService.ACTION_STOP
      }
    try {
      context.stopService(stopIntent)
    } catch (_: RuntimeException) {
      // Service already stopped or detached.
    }
  }
}
