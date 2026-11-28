# Notes on the 2026-11-28 13:57:38Z commit benchmark

This run used graph.rs snapshot 77fb3ae7df655263. The earlier run with 5a1df3370c4e62c1 frequently surfaced tests, docs, configuration and hidden vendor paths where the ground truth counted only changed source. Those misses informed the decision to downweight several of those categories. The rerun scored the same 200 commit tasks, so the recall@10 change from 0.39 to 0.47 is in-sample. [Results and paired intervals](commits.md)

Commit subjects are a proxy for user tasks and can be terse or refer to ticket numbers. The evaluation treats source files touched by the author as ground truth. Other files may still be relevant to the task. Grep TF-IDF reads file contents and took 1,543 ms per task on t3code, compared with 102 ms for relevant().
