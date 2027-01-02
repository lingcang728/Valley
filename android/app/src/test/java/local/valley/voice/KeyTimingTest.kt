package local.valley.voice

import local.valley.voice.ime.KeyTiming
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeyTimingTest {
    @Test fun rollingFromNineToSixToThreeKeepsTheOriginalKeys() {
        val nine = KeyTiming(1000, 910, composing = true)
        val six = KeyTiming(1150, 1000, composing = true)
        assertTrue(nine.protectTap(1110))
        assertTrue(six.protectTap(1220))
        assertFalse(six.protectTap(1310))
    }

    @Test fun firstKeyCanFlickAndAnOutstandingFirstResultDoesNotDisableProtection() {
        assertFalse(KeyTiming(1000, 0, composing = false).protectTap(1050))
        assertTrue(KeyTiming(1070, 1000, composing = false).protectTap(1120))
        assertTrue(KeyTiming(1300, 1000, composing = true).protectTap(1350))
    }

    @Test fun delayedDeliveryKeepsTheRealContactDuration() {
        val key = KeyTiming(1000, 500, composing = true)
        assertTrue(key.reading)
        assertTrue(key.graze(1024))
        assertFalse(key.graze(1060))
        assertTrue(key.together(1039))
        assertFalse(key.together(1055))
        assertFalse(KeyTiming(1000, 550, composing = true).reading)
    }
}
