//! Timing reports belong to one stream. Only the worker converts or writes rows.
mod archive;
mod capture;
#[cfg(test)]
mod tests;
