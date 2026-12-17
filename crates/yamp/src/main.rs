//! The public `yamp` executable: [`yamp::run`] with no extras.

fn main() -> anyhow::Result<()> {
    yamp::run(yamp::Extras::default())
}
