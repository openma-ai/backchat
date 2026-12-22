Pod::Spec.new do |s|
  s.name = 'MaboxBackgroundKeepAlive'
  s.version = '1.0.0'
  s.summary = 'Local-first OS background keep-alive for Mabox mobile WebView Wasm runtimes.'
  s.description = 'Acquires iOS 26+ BGContinuedProcessingTask (with UIApplication.beginBackgroundTask fallback) and signals expiration before OS suspension so Mabox can escalate online or suspend offline.'
  s.author = 'T3 Tools'
  s.homepage = 'https://t3tools.com'
  s.platform = :ios, '17.0'
  s.source = { :path => '.' }
  s.static_framework = true
  s.dependency 'ExpoModulesCore'
  s.source_files = '*.swift'
  s.frameworks = ['BackgroundTasks', 'UIKit']
end
