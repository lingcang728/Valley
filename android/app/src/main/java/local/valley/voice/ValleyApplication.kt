package local.valley.voice

import android.app.Application
import local.valley.voice.sync.SyncCoordinator
import local.valley.voice.sync.ValleyMobileRepository

class ValleyApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        ValleyMobileRepository.init(this)
        SyncCoordinator.init(this)
    }
}
