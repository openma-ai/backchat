import BackgroundTasks
import ExpoModulesCore
import Foundation
import UIKit

/// Shared coordinator ensuring at most one native background keep-alive handle
/// is active at a time (`INV_KEEPALIVE_NO_LEAK`) and registering the iOS 26+
/// `BGContinuedProcessingTask` identifier during app launch.
final class MaboxKeepAliveCoordinator {
  static let shared = MaboxKeepAliveCoordinator()

  static var taskIdentifier: String {
    let bundleId = Bundle.main.bundleIdentifier ?? "com.t3tools.t3code"
    return "\(bundleId).mabox.local-runtime"
  }

  private let lock = NSLock()
  private var activeTaskId: String?
  private var activeMode: String = "none"
  private var bgTaskIdentifier: UIBackgroundTaskIdentifier = .invalid
  private var registeredScheduler = false
  private var expiringListener: (([String: Any]) -> Void)?

  // Type-erased iOS 26+ `BGContinuedProcessingTask` holder so the file builds
  // cleanly on SDKs with deployment target iOS 17.0 (iPhone + iPad).
  private var activeContinuedTask: AnyObject?

  func setExpiringListener(_ listener: (([String: Any]) -> Void)?) {
    lock.withLock {
      expiringListener = listener
    }
  }

  func registerTaskHandlerAtLaunch() {
    let shouldRegister: Bool = lock.withLock {
      if registeredScheduler { return false }
      registeredScheduler = true
      return true
    }
    guard shouldRegister else { return }

    #if compiler(>=6.2)
      if #available(iOS 26.0, *) {
        BGTaskScheduler.shared.register(
          forTaskWithIdentifier: Self.taskIdentifier,
          using: nil
        ) { [weak self] task in
          self?.handleContinuedProcessingLaunch(task)
        }
      }
    #endif
  }

  func acquire(
    taskId: String,
    title: String,
    subtitle: String
  ) -> [String: Any] {
    releaseAll(success: true)

    #if compiler(>=6.2)
      if #available(iOS 26.0, *) {
        let request = BGContinuedProcessingTaskRequest(
          identifier: Self.taskIdentifier,
          title: title.isEmpty ? "Mabox local runtime" : title,
          subtitle: subtitle.isEmpty ? "Running on-device sandbox job" : subtitle
        )
        request.strategy = .fail
        do {
          try BGTaskScheduler.shared.submit(request)
          lock.withLock {
            activeTaskId = taskId
            activeMode = "ios_bg_continued_processing"
          }
          return [
            "acquired": true,
            "taskId": taskId,
            "mode": "ios_bg_continued_processing",
            "platform": "ios",
          ]
        } catch {
          // Fall through cleanly to bounded UIApplication background task when
          // the system declines continued processing (e.g. simulator or power mode).
        }
      }
    #endif

    var acquiredTask = UIBackgroundTaskIdentifier.invalid
    let startBlock = {
      acquiredTask = UIApplication.shared.beginBackgroundTask(
        withName: "mabox-local-runtime:\(taskId)"
      ) { [weak self] in
        self?.emitExpiring(taskId: taskId, reason: "ios_bg_task_expiring")
        self?.release(taskId: taskId, success: false)
      }
    }

    if Thread.isMainThread {
      startBlock()
    } else {
      DispatchQueue.main.sync(execute: startBlock)
    }

    guard acquiredTask != .invalid else {
      return [
        "acquired": false,
        "taskId": taskId,
        "mode": "none",
        "platform": "ios",
        "reason": "ios_bg_task_unavailable",
      ]
    }

    lock.withLock {
      activeTaskId = taskId
      activeMode = "ios_begin_background_task"
      bgTaskIdentifier = acquiredTask
    }

    return [
      "acquired": true,
      "taskId": taskId,
      "mode": "ios_begin_background_task",
      "platform": "ios",
    ]
  }

  func updateProgress(
    taskId: String,
    completed: Int64,
    total: Int64,
    subtitle: String?
  ) -> Bool {
    #if compiler(>=6.2)
      if #available(iOS 26.0, *) {
        let task: BGContinuedProcessingTask? = lock.withLock {
          guard activeTaskId == taskId else { return nil }
          return activeContinuedTask as? BGContinuedProcessingTask
        }
        guard let continuedTask = task else { return false }
        if total > 0 {
          continuedTask.progress.totalUnitCount = total
          continuedTask.progress.completedUnitCount = min(max(0, completed), total)
        }
        if let subtitle, !subtitle.isEmpty {
          continuedTask.updateTitle(continuedTask.title, subtitle: subtitle)
        }
        return true
      }
    #endif
    return false
  }

  @discardableResult
  func release(taskId: String, success: Bool = true) -> Bool {
    let matches: Bool = lock.withLock { activeTaskId == taskId }
    guard matches else { return false }
    releaseAll(success: success)
    return true
  }

  func releaseAll(success: Bool = true) {
    let snapshot: (UIBackgroundTaskIdentifier, AnyObject?) = lock.withLock {
      let bg = bgTaskIdentifier
      let continued = activeContinuedTask
      activeTaskId = nil
      activeMode = "none"
      bgTaskIdentifier = .invalid
      activeContinuedTask = nil
      return (bg, continued)
    }

    #if compiler(>=6.2)
      if #available(iOS 26.0, *), let continued = snapshot.1 as? BGContinuedProcessingTask {
        continued.setTaskCompleted(success: success)
      }
    #endif

    if snapshot.0 != .invalid {
      let endBlock = {
        UIApplication.shared.endBackgroundTask(snapshot.0)
      }
      if Thread.isMainThread {
        endBlock()
      } else {
        DispatchQueue.main.async(execute: endBlock)
      }
    }
  }

  func status() -> [String: Any] {
    lock.withLock {
      let available: String
      #if compiler(>=6.2)
        if #available(iOS 26.0, *) {
          available = "ios_bg_continued_processing"
        } else {
          available = "ios_begin_background_task"
        }
      #else
        available = "ios_begin_background_task"
      #endif
      return [
        "active": activeTaskId != nil,
        "taskId": activeTaskId as Any,
        "mode": activeMode,
        "supportedMode": available,
        "platform": "ios",
      ]
    }
  }

  #if compiler(>=6.2)
    @available(iOS 26.0, *)
    private func handleContinuedProcessingLaunch(_ task: BGTask) {
      guard let continued = task as? BGContinuedProcessingTask else {
        task.setTaskCompleted(success: false)
        return
      }

      let currentTaskId: String? = lock.withLock {
        guard let id = activeTaskId else { return nil }
        activeContinuedTask = continued
        return id
      }

      guard let taskId = currentTaskId else {
        // JS already finished or returned to foreground before the OS handed over
        // the task: settle immediately so we never leak an OS keep-alive handle.
        continued.setTaskCompleted(success: true)
        return
      }

      continued.expirationHandler = { [weak self] in
        self?.emitExpiring(taskId: taskId, reason: "ios_bg_continued_expiring")
        self?.release(taskId: taskId, success: false)
      }
    }
  #endif

  private func emitExpiring(taskId: String, reason: String) {
    let listener = lock.withLock { expiringListener }
    listener?([
      "taskId": taskId,
      "reason": reason,
      "platform": "ios",
    ])
  }
}

public final class MaboxBackgroundKeepAliveSubscriber: ExpoAppDelegateSubscriber {
  public func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
  ) -> Bool {
    MaboxKeepAliveCoordinator.shared.registerTaskHandlerAtLaunch()
    return true
  }

  public func applicationDidBecomeActive(_ application: UIApplication) {
    // Returning to foreground immediately releases any lingering OS keep-alive
    // handle (`INV_KEEPALIVE_NO_LEAK`).
    MaboxKeepAliveCoordinator.shared.releaseAll(success: true)
  }
}

public final class MaboxBackgroundKeepAliveModule: Module {
  public func definition() -> ModuleDefinition {
    Name("MaboxBackgroundKeepAlive")

    Events("onExpiring")

    OnStartObserving {
      MaboxKeepAliveCoordinator.shared.setExpiringListener { [weak self] payload in
        self?.sendEvent("onExpiring", payload)
      }
    }

    OnStopObserving {
      MaboxKeepAliveCoordinator.shared.setExpiringListener(nil)
    }

    OnDestroy {
      MaboxKeepAliveCoordinator.shared.setExpiringListener(nil)
      MaboxKeepAliveCoordinator.shared.releaseAll(success: true)
    }

    AsyncFunction("acquire") { (taskId: String, title: String, subtitle: String) in
      MaboxKeepAliveCoordinator.shared.acquire(
        taskId: taskId,
        title: title,
        subtitle: subtitle
      )
    }

    Function("updateProgress") { (taskId: String, completed: Int64, total: Int64, subtitle: String?) in
      MaboxKeepAliveCoordinator.shared.updateProgress(
        taskId: taskId,
        completed: completed,
        total: total,
        subtitle: subtitle
      )
    }

    AsyncFunction("release") { (taskId: String) in
      MaboxKeepAliveCoordinator.shared.release(taskId: taskId, success: true)
    }

    AsyncFunction("releaseAll") {
      MaboxKeepAliveCoordinator.shared.releaseAll(success: true)
    }

    Function("getStatus") {
      MaboxKeepAliveCoordinator.shared.status()
    }
  }
}
