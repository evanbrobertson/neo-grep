//! Integration tests for `neog_search`: behavior against expected output, and a differential
//! comparison with the pinned `rg 16.0.0`.

#[cfg(test)]
mod behavior;
#[cfg(test)]
mod differential;
#[cfg(test)]
mod fastpaths;
#[cfg(test)]
mod prefetch;
#[cfg(test)]
mod printer;
#[cfg(test)]
mod split;
#[cfg(test)]
mod support;
