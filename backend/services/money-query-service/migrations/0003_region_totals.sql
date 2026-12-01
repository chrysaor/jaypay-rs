create table region_total (address text not null, balance bigint not null, updated_at timestamp(6) with time zone not null, primary key (address));
create table region_daily_total (address text not null, day date not null, balance bigint not null, updated_at timestamp(6) with time zone not null, primary key (address, day));
create table kafka_consumer_offset (consumer_group varchar(255) not null, topic varchar(255) not null, kafka_partition integer not null, next_offset bigint not null, primary key (consumer_group, topic, kafka_partition));
