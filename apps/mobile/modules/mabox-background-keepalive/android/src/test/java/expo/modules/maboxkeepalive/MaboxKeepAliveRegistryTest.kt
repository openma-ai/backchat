package expo.modules.maboxkeepalive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test

class MaboxKeepAliveRegistryTest {
  @Before
  fun setUp() {
    MaboxKeepAliveRegistry.activeTaskId = null
    MaboxKeepAliveRegistry.expiringListener = null
  }

  @Test
  fun emitExpiringForwardsTaskIdReasonAndPlatform() {
    var received: Map<String, Any>? = null
    MaboxKeepAliveRegistry.expiringListener = { payload -> received = payload }
    MaboxKeepAliveRegistry.emitExpiring("job-42", "android_fgs_timeout")
    assertEquals("job-42", received?.get("taskId"))
    assertEquals("android_fgs_timeout", received?.get("reason"))
    assertEquals("android", received?.get("platform"))
  }

  @Test
  fun registryStartsCleanWithoutLeakedTaskId() {
    assertNull(MaboxKeepAliveRegistry.activeTaskId)
  }
}
