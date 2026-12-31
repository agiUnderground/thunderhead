package conceptspace

func init() {
	// The engine seeds each observation's sampled-prober RNG with the time so
	// live frames sample different points; in tests the seed is fixed to the
	// observation id, so the same frame is always sampled at the same points
	// and a run cannot flake on an unlucky phase.
	deterministicRNGSeed = true
}
