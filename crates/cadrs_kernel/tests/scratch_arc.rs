//! Scratch (not for committing).
use cadrs_kernel::native::NativeKernel;
use cadrs_kernel::*;
use nalgebra::{Point2, Point3, Unit, Vector3};
#[test]
#[ignore]
fn arc() {
    let d = std::env::var("D").unwrap();
    let mut k = NativeKernel::new();
    let target = k
        .read_body(&std::fs::read(format!("{d}/cut47-0.0000-1.0000.target")).unwrap())
        .unwrap();
    let tool = k
        .read_body(&std::fs::read(format!("{d}/cut47-0.0000-1.0000.tool")).unwrap())
        .unwrap();
    for f in k.faces(target).unwrap() {
        println!(
            "target face {:?} {:?} area {:.4} centre {:.4?} r {:?}",
            f.id,
            f.kind,
            f.area,
            f.center.coords.as_slice(),
            f.radius
        );
    }
    let plane = Plane {
        origin: Point3::new(-17.499925434782618, -10.00007456521741, -3.0),
        x_dir: Unit::new_normalize(Vector3::new(
            -2.485569024294338e-5,
            -0.9999999996910973,
            0.0,
        )),
        normal: Vector3::z_axis(),
    };
    let m = SolidMotion::Path {
        path: vec![PathCurve::Sketch {
            plane,
            curve: Curve2::Arc {
                center: Point2::origin(),
                radius: 2.9999254357092746,
                start_angle: 0.0,
                sweep: 1.5708460381753968,
                source: None,
            },
        }],
        up: Vector3::z_axis(),
    };
    let v0 = k.mass_properties(target).unwrap().volume;
    match k.cut_swept_exact(target, tool, &m) {
        Ok(r) => println!(
            "cut: removed {}",
            v0 - k.mass_properties(r.bodies[0]).unwrap().volume
        ),
        Err(e) => println!("FAILED {e}"),
    }
}
