const { withInfoPlist } = require("expo/config-plugins");

/**
 * Registers the iOS 26+ `BGContinuedProcessingTask` identifier for Mabox's
 * local-first on-device WebView Wasm runtime in Info.plist without overwriting
 * existing `BGTaskSchedulerPermittedIdentifiers`.
 */
module.exports = function withMaboxBackgroundKeepAlive(config) {
  return withInfoPlist(config, (nextConfig) => {
    const bundleIdentifier = nextConfig.ios?.bundleIdentifier || "com.t3tools.t3code";
    const taskIdentifier = `${bundleIdentifier}.mabox.local-runtime`;
    const existing = Array.isArray(nextConfig.modResults.BGTaskSchedulerPermittedIdentifiers)
      ? nextConfig.modResults.BGTaskSchedulerPermittedIdentifiers
      : [];
    if (!existing.includes(taskIdentifier)) {
      nextConfig.modResults.BGTaskSchedulerPermittedIdentifiers = [...existing, taskIdentifier];
    }
    return nextConfig;
  });
};
