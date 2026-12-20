class Note < ApplicationRecord
  belongs_to :thread_item, class_name: Post::KLASS.to_s

  def go = thread_item.reblog?
end
