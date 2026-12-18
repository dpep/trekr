module Billing
  class InvoicesController < ActionController::Base
    def index
      posts_path
      main_app.posts_path
    end
  end

  class PostsController < ActionController::Base
    def index = nil
  end
end
