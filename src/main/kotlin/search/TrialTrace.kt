package search

/**
 * Stage outputs of [runTrial] (placements, routing runs, ports, controls, harness, beacons, drains, heat, poles, the
 * layout), for the Rust port's parity tests (tests/golden/src/TrialDump.java). Nothing is recorded unless [sink] is set.
 */
object TrialTrace {
    @JvmField @Volatile var sink: ((String, Any?) -> Unit)? = null
    /** No wall-clock budget for the router's endgame (its rounds alone bound it), so that runs repeat exactly. */
    @JvmField @Volatile var untimed = false
    @JvmStatic fun emit(stage: String, value: Any?) { sink?.invoke(stage, value) }
}
