package dev.imkr.app

import android.app.Application

class ImkrApplication : Application() {
    val graph: AppGraph by lazy { AppGraph(this) }
}
