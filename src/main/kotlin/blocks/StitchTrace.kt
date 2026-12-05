package blocks

/**
 * Every stitch a floorplan's [Stitching] routes (its arrangement and what came of it), for the Rust port's parity tests
 * (tests/golden/src/StitchDump.java). Nothing is recorded unless [sink] is set.
 */
object StitchTrace {
    @JvmField @Volatile var sink: ((Arrangement, StitchAttempt) -> Unit)? = null
    @JvmStatic fun emit(arr: Arrangement, r: StitchAttempt) { sink?.invoke(arr, r) }
}
