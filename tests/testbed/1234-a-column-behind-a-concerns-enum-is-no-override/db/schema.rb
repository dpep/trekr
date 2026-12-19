ActiveRecord::Schema[8.0].define(version: 1) do
  create_table "posts" do |t|
    t.integer "visibility"
  end

  create_table "notes" do |t|
    t.integer "visibility"
  end
end
