//! expect: ok
patch jobs base #4be1c0a7 {
    enum Job {
        Waiting,
        Running(Task),
        Failed(u32),
    }

    migrate Job#a1b2c3d4 -> Job (old) {
        let code = Job#a1b2c3d4::Failed(7);
        match old {
            Job#a1b2c3d4::Failed(code) => { return Job::Failed(code); },
            Job#a1b2c3d4::Running(_) => { return Job::Waiting; },
            _ => { return Job::Running(Task { id: 1 }); },
        }
    }
}
