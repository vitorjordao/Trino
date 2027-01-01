cargo test -p trino-asset-pipeline --test merge the_memory_report 2>&1 | tail -30
exit ${PIPESTATUS[0]}
