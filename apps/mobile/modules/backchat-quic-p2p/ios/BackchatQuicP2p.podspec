Pod::Spec.new do |s|
  s.name = 'BackchatQuicP2p'
  s.version = '1.0.0'
  s.summary = 'Native iOS NWProtocolQUIC P2P tunnel and STUN candidate discovery for Backchat.'
  s.description = 'Discovers local and STUN server-reflexive candidates, punches UDP holes, establishes certificate-pinned NWProtocolQUIC connections, and bridges local loopback TCP streams over multiplexed QUIC streams using only Apple system frameworks.'
  s.author = 'T3 Tools'
  s.homepage = 'https://t3tools.com'
  s.platform = :ios, '17.0'
  s.source = { :path => '.' }
  s.static_framework = true
  s.dependency 'ExpoModulesCore'
  s.source_files = '*.swift'
  s.frameworks = ['Network', 'CryptoKit', 'Security']
end
