class Post < ApplicationRecord
  KLASS = "Status"
  with_options class_name: "Status" do
    with_options class_name: KLASS.to_s do
      belongs_to :thread_item
    end
    belongs_to :reply, polymorphic: true
  end
  belongs_to :other_item, class_name: KLASS.to_s

  def go
    thread_item.reblog?
    other_item.reblog?
    reply.reblog?
  end
end
class Note < ApplicationRecord
  with_options class_name: Post::KLASS.to_s do
    belongs_to :thread_item
  end
  def go = thread_item.reblog?
end
