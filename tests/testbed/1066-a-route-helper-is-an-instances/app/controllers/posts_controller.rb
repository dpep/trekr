class PostsController < ActionController::Base
  def index = posts_path

  posts_path

  [1].each { posts_path }

  before_action { posts_path }

  def self.guard
    before_action { posts_path }
    [1].each { posts_path }
  end
end
